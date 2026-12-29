//! What the car and the driver can wear, from the game's packs and folders.

use gearbox_platform::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use gearbox_gbx::replay::Ghost;
use gearbox_packs::assets::Car;
use gearbox_packs::install::{self, Game as Install};
use gearbox_packs::packs::PackSet;
use gearbox_packs::visual::{Build, CarSkin, Texture};
use gearbox_render::paint::rgb;
use gearbox_render::pilot::DriverLook;

use crate::profile;
use crate::settings::{Settings, SkinChoice};

/// Where the stadium car's skins are, next to the game's folder of maps.
const SKINS: &str = "Skins/Models/CarSport";

/// Where a skin of the stadium car comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CarSource {
    /// The one that is not of any country.
    World,
    Country(&'static str),
    Archive(PathBuf),
}

impl CarSource {
    /// What the stadium car of a run wears. The default stands in for a skin that is not on this computer.
    pub fn of_run(install: &Install, ghost: &Ghost) -> Option<Self> {
        if ghost.player_model.as_deref() != Some(Car::Sport.name()) {
            return None;
        }
        let archive = profile::skin_file(install, ghost).map(Self::Archive);
        Some(archive.or_else(|| Self::of_country(&ghost.skins)).unwrap_or(Self::World))
    }

    /// The game's own skins are not files, but have the country in their name.
    fn of_country(skins: &[(String, Option<[u8; 32]>)]) -> Option<Self> {
        let code_in = |path: &str| {
            let code = path.strip_suffix(".zip")?.rsplit_once("\\Stadium_")?.1;
            COUNTRIES.iter().find(|(known, _)| *known == code)
        };
        skins.iter().find_map(|(path, _)| code_in(path)).map(|&(code, _)| Self::Country(code))
    }

    /// The skin's files, or nothing for the one that every car starts with.
    pub fn read(&self, install: &Install) -> Option<Arc<CarSkin>> {
        let skin = match self {
            Self::World => return None,
            Self::Country(code) => install.open().and_then(|packs| CarSkin::of_country(&packs, code)),
            Self::Archive(file) => CarSkin::read(file),
        };
        skin.inspect_err(|error| gearbox_platform::log!("car skin {self:?}: {error:#}")).ok().map(Arc::new)
    }

    fn icon(&self, packs: &PackSet) -> Result<Texture> {
        let country = |code: &str| {
            let path = format!("{SKINS}/Stadium_{code}/Icon.tga");
            Texture::decode(&path, packs.read_path(&path)?)
        };
        match self {
            Self::World => country("World"),
            Self::Country(code) => country(code),
            Self::Archive(file) => CarSkin::icon(file),
        }
    }

    /// Its small picture, cut to a shape as wide as `aspect` times its height.
    pub fn small_picture(&self, packs: &PackSet, aspect: f32) -> Result<image::RgbaImage> {
        let icon = self.icon(packs)?.rgba8()?;
        let height = ((icon.width() as f32 / aspect) as u32).clamp(1, icon.height());
        let above = (icon.height() - height) / 2;
        Ok(image::imageops::crop_imm(&icon, 0, above, icon.width(), height).to_image())
    }
}

/// What the car and the driver wear.
#[derive(Clone, Debug, PartialEq)]
pub struct Outfit {
    pub car: CarSource,
    pub driver: DriverLook,
}

/// A skin to choose.
#[derive(Clone, Debug)]
pub struct Skin {
    pub choice: SkinChoice,
    pub name: String,
    pub source: CarSource,
}

pub struct Wardrobe {
    /// The Olympic code of the player's country, if the packs have skins for it.
    country: Option<&'static str>,
    pub skins: Vec<Skin>,
}

impl Wardrobe {
    pub fn open(install: &Install, region: &str) -> Self {
        let mut wardrobe = Self { country: country_code(region), skins: Vec::new() };
        wardrobe.refresh(install);
        wardrobe
    }

    #[cfg(test)]
    pub fn of(skins: Vec<Skin>) -> Self {
        Self { country: None, skins }
    }

    /// Look for the skins again.
    pub fn refresh(&mut self, install: &Install) {
        let folders = install::maps_dirs(Some(install));
        let folders = folders.iter().filter_map(|maps| Some(maps.parent()?.join(SKINS)));
        let mut own: Vec<Skin> = folders.flat_map(|folder| skins_in(&folder)).collect();
        own.sort_by_key(|skin| skin.name.to_lowercase());
        self.skins = own;
    }

    /// The player comes from another country now.
    pub fn move_to(&mut self, region: &str) {
        self.country = country_code(region);
    }

    fn country_skin(&self) -> CarSource {
        self.country.map_or(CarSource::World, CarSource::Country)
    }

    pub fn car(&self, choice: &SkinChoice) -> CarSource {
        let chosen = self.skins.iter().find(|skin| skin.choice == *choice);
        chosen.map_or_else(|| self.country_skin(), |skin| skin.source.clone())
    }

    pub fn outfit(&self, settings: &Settings) -> Outfit {
        Outfit { car: self.car(&settings.skin), driver: self.driver(settings) }
    }

    pub fn driver(&self, settings: &Settings) -> DriverLook {
        DriverLook {
            build: if settings.first_build { Build::A } else { Build::B },
            country: self.country.filter(|_| !settings.plain_suit),
            light: rgb(settings.hue()),
        }
    }
}

fn skins_in(folder: &Path) -> Vec<Skin> {
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    let skin = |file: PathBuf| {
        let name = file.file_name()?.to_str()?.to_owned();
        file.extension()?.eq_ignore_ascii_case("zip").then(|| Skin {
            name: title(&name),
            choice: SkinChoice::File(name),
            source: CarSource::Archive(file),
        })
    };
    entries.filter_map(|entry| skin(entry.ok()?.path())).collect()
}

/// A file's name without its ending, and without the long identifier that the game adds to a
/// downloaded skin.
fn title(name: &str) -> String {
    let stem = Path::new(name).file_stem().map_or(name.into(), |stem| stem.to_string_lossy());
    let is_identifier =
        |end: &str| end.len() == 36 && end.chars().all(|letter| letter.is_ascii_hexdigit() || letter == '-');
    match stem.rsplit_once('_') {
        Some((title, end)) if is_identifier(end) => title.to_owned(),
        _ => stem.into_owned(),
    }
}

pub fn country_code(country: &str) -> Option<&'static str> {
    COUNTRIES.iter().find(|(_, name)| *name == country).map(|&(code, _)| code)
}

/// The countries with skins in the packs, by the names the game gives them.
pub const COUNTRIES: [(&str, &str); 112] = [
    ("AFG", "Afghanistan"),
    ("ALB", "Albania"),
    ("ALG", "Algeria"),
    ("AND", "Andorra"),
    ("ANG", "Angola"),
    ("ARG", "Argentina"),
    ("ARM", "Armenia"),
    ("AUS", "Australia"),
    ("AUT", "Austria"),
    ("AZE", "Azerbaijan"),
    ("BAH", "Bahamas"),
    ("BRN", "Bahrain"),
    ("BAN", "Bangladesh"),
    ("BLR", "Belarus"),
    ("BEL", "Belgium"),
    ("BOL", "Bolivia"),
    ("BIH", "Bosnia and Herzegovina"),
    ("BRA", "Brazil"),
    ("BUL", "Bulgaria"),
    ("CAM", "Cambodia"),
    ("CMR", "Cameroon"),
    ("CAN", "Canada"),
    ("CHI", "Chile"),
    ("COL", "Colombia"),
    ("CGO", "Congo"),
    ("CRC", "Costa Rica"),
    ("CRO", "Croatia"),
    ("CUB", "Cuba"),
    ("CYP", "Cyprus"),
    ("CZE", "Czechia"),
    ("COD", "DR Congo"),
    ("DEN", "Denmark"),
    ("ECU", "Ecuador"),
    ("EGY", "Egypt"),
    ("EST", "Estonia"),
    ("FIN", "Finland"),
    ("FRA", "France"),
    ("GAB", "Gabon"),
    ("GEO", "Georgia"),
    ("GER", "Germany"),
    ("GRE", "Greece"),
    ("GUA", "Guatemala"),
    ("HON", "Honduras"),
    ("HUN", "Hungary"),
    ("ISL", "Iceland"),
    ("IND", "India"),
    ("INA", "Indonesia"),
    ("IRI", "Iran"),
    ("IRQ", "Iraq"),
    ("IRL", "Ireland"),
    ("ISR", "Israel"),
    ("ITA", "Italy"),
    ("CIV", "Ivory Coast"),
    ("JAM", "Jamaica"),
    ("JPN", "Japan"),
    ("JOR", "Jordan"),
    ("KAZ", "Kazakhstan"),
    ("KUW", "Kuwait"),
    ("LAT", "Latvia"),
    ("LIB", "Lebanon"),
    ("LBA", "Libya"),
    ("LIE", "Liechtenstein"),
    ("LTU", "Lithuania"),
    ("LUX", "Luxembourg"),
    ("MAD", "Madagascar"),
    ("CHN", "Mainland China"),
    ("MAS", "Malaysia"),
    ("MLI", "Mali"),
    ("MLT", "Malta"),
    ("MEX", "Mexico"),
    ("MDA", "Moldova"),
    ("MGL", "Mongolia"),
    ("MNE", "Montenegro"),
    ("MAR", "Morocco"),
    ("NED", "Netherlands"),
    ("NZL", "New Zealand"),
    ("NGR", "Nigeria"),
    ("MKD", "North Macedonia"),
    ("NOR", "Norway"),
    ("PAK", "Pakistan"),
    ("PAN", "Panama"),
    ("PAR", "Paraguay"),
    ("PER", "Peru"),
    ("PHI", "Philippines"),
    ("POL", "Poland"),
    ("POR", "Portugal"),
    ("QAT", "Qatar"),
    ("ROU", "Romania"),
    ("RUS", "Russia"),
    ("KSA", "Saudi Arabia"),
    ("SEN", "Senegal"),
    ("SRB", "Serbia"),
    ("SGP", "Singapore"),
    ("SVK", "Slovakia"),
    ("SLO", "Slovenia"),
    ("RSA", "South Africa"),
    ("KOR", "South Korea"),
    ("ESP", "Spain"),
    ("SWE", "Sweden"),
    ("SUI", "Switzerland"),
    ("SYR", "Syria"),
    ("THA", "Thailand"),
    ("TUN", "Tunisia"),
    ("TUR", "Türkiye"),
    ("UKR", "Ukraine"),
    ("UAE", "United Arab Emirates"),
    ("GBR", "United Kingdom"),
    ("USA", "United States"),
    ("URU", "Uruguay"),
    ("UZB", "Uzbekistan"),
    ("VEN", "Venezuela"),
    ("VIE", "Vietnam"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn wardrobe(country: Option<&'static str>) -> Wardrobe {
        let skin =
            |choice, name: &str| Skin { choice, name: name.into(), source: CarSource::Archive(name.into()) };
        let skins = vec![skin(SkinChoice::File("own.zip".into()), "own")];
        Wardrobe { country, skins }
    }

    #[test]
    fn titles_leave_out_what_the_game_adds() {
        assert_eq!(title("Fast_car_01234567-89ab-cdef-0123-456789abcdef.zip"), "Fast_car");
        assert_eq!(title("Fast_car.zip"), "Fast_car");
    }

    #[test]
    fn a_run_in_a_countrys_skin_names_the_country() {
        let skins = |names: &[&str]| -> Vec<_> {
            names.iter().map(|name| (format!("Skins\\Models\\CarSport\\{name}.zip"), None)).collect()
        };
        let usa = Some(CarSource::Country("USA"));
        assert_eq!(CarSource::of_country(&skins(&["Stadium", "Stadium_USA"])), usa);
        assert_eq!(CarSource::of_country(&skins(&["Stadium", "Stadium_fast"])), None);
    }

    #[test]
    fn a_skin_that_is_gone_falls_back_to_the_countrys() {
        let wardrobe = wardrobe(country_code("France"));
        assert_eq!(wardrobe.car(&SkinChoice::File("own.zip".into())), CarSource::Archive("own".into()));
        assert_eq!(wardrobe.car(&SkinChoice::Country), CarSource::Country("FRA"));
        assert_eq!(wardrobe.car(&SkinChoice::File("gone.zip".into())), CarSource::Country("FRA"));
    }

    #[test]
    fn a_country_without_a_skin_wears_the_worlds() {
        let wardrobe = wardrobe(country_code("Tuvalu"));
        assert_eq!(wardrobe.car(&SkinChoice::Country), CarSource::World);
        let mut settings = Settings::default();
        settings.plain_suit = false;
        assert_eq!(wardrobe.driver(&settings).country, None);
    }
}
