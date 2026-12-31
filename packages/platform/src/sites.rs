//! Which sites the plugins may read from, for the player and for the server of the one in browsers.

/// The only sites that plugins reach, with everything below them.
const SITES: [&str; 6] = [
    "trackmania.exchange",
    "mania.exchange",
    "item.exchange",
    "openplanet.dev",
    "api.github.com",
    // The skid marks of Modless Skids.
    "assets.xk.io",
];

/// The largest answer that is kept, in bytes.
pub const LARGEST_ANSWER: u64 = 128 << 20;
/// Where the server of the player in browsers passes on what those sites answer.
pub const RELAY: &str = "/web/";
/// What that server answers when a site can't be reached, with the reason.
pub const UNREACHABLE: u16 = 599;

pub fn is_allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default().to_lowercase();
    SITES.iter().any(|site| {
        host.strip_suffix(site).is_some_and(|before| before.is_empty() || before.ends_with('.'))
            && host.chars().all(|letter| letter.is_ascii_alphanumeric() || matches!(letter, '.' | '-'))
    })
}

/// Asks for the id of the account that the answers are for.
pub const OWN_ACCOUNT: &str = "nadeo:account";

/// What Nadeo's servers answer, which only the player itself may ask for, not its plugins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nadeo {
    /// Needs the user's service account.
    Service,
    /// Needs it too, but with a key of its own.
    Core,
    /// The answer to [`OWN_ACCOUNT`].
    Account,
    /// The names of players, which need the user's keys for applications.
    Names,
    /// A track, a ghost or a picture, for everybody.
    File,
}

/// Where the parts of [`QUESTIONS`] before the first slash are.
const SERVICES: [(&str, &str); 3] = [
    ("live-services.trackmania.nadeo.live/api/", "live/"),
    // The game's scripts know the second address, the documentation the first.
    ("meet.trackmania.nadeo.club/api/", "meet/"),
    ("meet.trackmania.nadeo.live/api/", "meet/"),
];

/// The only questions to Nadeo's servers, where `*` is an id. None of them changes anything there,
/// and none of them tells a password or lets somebody join a server.
const QUESTIONS: [&str; 88] = [
    "live/campaign/official",
    "live/campaign/weekly-shorts",
    "live/campaign/weekly-grands",
    "live/campaign/cup-of-the-week",
    "live/campaign/learn",
    "live/token/club",
    "live/token/club/mine",
    "live/token/club/player/info",
    "live/token/club/room",
    "live/token/club/campaign",
    "live/token/club/activity-featured",
    "live/token/club/map-review",
    "live/token/club/competition",
    "live/token/club/bucket/*/all",
    "live/token/club/player-vip/map/*",
    "live/token/club/*",
    "live/token/club/*/activity",
    "live/token/club/*/ad/*",
    "live/token/club/*/bucket/*",
    "live/token/club/*/campaign",
    "live/token/club/*/campaign/*",
    "live/token/club/*/folder",
    "live/token/club/*/map-review/*",
    "live/token/club/*/map-review/*/map",
    "live/token/club/*/map-review/*/map/mine",
    "live/token/club/*/map-review/*/waiting-time",
    "live/token/club/*/member",
    "live/token/club/*/member/*",
    "live/token/club/*/news/*",
    "live/token/club/*/room/*",
    "live/token/club/*/vip/map/*",
    "live/token/campaign/month",
    "live/token/campaign/menu/media",
    "live/token/campaign/menu/media/active",
    "live/token/channel/*",
    "live/token/channel/*/grid",
    "live/token/leaderboard/group/map",
    "live/token/leaderboard/group/map/club/*",
    "live/token/leaderboard/group/*",
    "live/token/leaderboard/group/*/top",
    "live/token/leaderboard/group/*/club/*",
    "live/token/leaderboard/group/*/club/*/top",
    "live/token/leaderboard/group/*/map",
    "live/token/leaderboard/group/*/map/club/*",
    "live/token/leaderboard/group/*/map/*",
    "live/token/leaderboard/group/*/map/*/level",
    "live/token/leaderboard/group/*/map/*/medals",
    "live/token/leaderboard/group/*/map/*/top",
    "live/token/leaderboard/group/*/map/*/surround/*/*",
    "live/token/leaderboard/group/*/map/*/club/*",
    "live/token/leaderboard/group/*/map/*/club/*/top",
    "live/token/leaderboard/group/*/map/*/club/*/surround/*/*",
    "live/token/leaderboard/ranked",
    "live/token/leaderboard/ranked/top",
    "live/token/leaderboard/trophy",
    "live/token/map/favorite",
    "live/token/map/get-multiple",
    "live/token/map/*",
    "live/token/splashscreen",
    "live/token/splashscreen/*",
    "meet/cups-of-the-day",
    "meet/cup-of-the-day/current",
    "meet/competitions/*",
    "meet/competitions/activityId/*",
    "meet/competitions/*/leaderboard",
    "meet/competitions/*/leaderboard/participants",
    "meet/competitions/*/participants/*/matches",
    "meet/competitions/*/rounds",
    "meet/challenges/*",
    "meet/challenges/*/leaderboard",
    "meet/challenges/*/leaderboard/players",
    "meet/challenges/*/records/players",
    "meet/rounds/*/matches",
    "meet/matches/*",
    "meet/matches/*/results",
    "meet/matches/*/participants",
    "meet/matchmaking/*/division/display-rules",
    "meet/matchmaking/*/leaderboard",
    "meet/matchmaking/*/leaderboard/me",
    "meet/matchmaking/*/player-status",
    "meet/matchmaking/*/progression/players",
    "meet/matchmaking/*/stats/*",
    "meet/me/competitions",
    "meet/me/competitions/current",
    "meet/me/matches",
    "meet/me/super-royal/current",
    "meet/me/super-royal/stats",
    "meet/super-royal/stats/*",
];

/// What the game's scripts want to have done: get into a room, and wear or take off a club's tag. Only a
/// server of the user's own hears that.
const ORDERS: [&str; 3] =
    ["live/token/channel/*/join", "live/token/club/*/room/*/join", "live/token/club/*/tag"];

/// The records of players.
const RECORDS: &str = "prod.trackmania.core.nadeo.online/v2/mapRecords/by-account/";

/// The club tags that players wear.
const TAGS: &str = "prod.trackmania.core.nadeo.online/accounts/clubTags/";

const NAMES: &str = "api.trackmania.com/api/display-names";

/// The files on Nadeo's servers that need no account.
const FILES: [&str; 7] = [
    "core.trackmania.nadeo.live/mapRecords/*/replay",
    "core.trackmania.nadeo.live/maps/*/*",
    "core.trackmania.nadeo.live/storageObjects/*",
    "trackmania-prod-media-s3.cdn.ubi.com/media/image/live-api/*",
    "trackmania-prod-media-s3.cdn.ubi.com/media/image/live-api/*/*",
    "trackmania-prod-media-s3.cdn.ubi.com/media/image/live-api/*/*/*",
    "trackmania-status.cdn.ubi.com/status.json",
];

/// Whether an address is one of Nadeo's that the player reads.
pub fn nadeo(url: &str) -> Option<Nadeo> {
    if url == OWN_ACCOUNT {
        return Some(Nadeo::Account);
    }
    let (address, question) = url.strip_prefix("https://")?.split_once('?').unwrap_or((&url[8..], ""));
    let kind = match service(address) {
        Some(asked) if QUESTIONS.iter().any(|pattern| fits(&asked, pattern)) => Nadeo::Service,
        None if [RECORDS, TAGS].contains(&address) => Nadeo::Core,
        None if address == NAMES => Nadeo::Names,
        None if FILES.iter().any(|pattern| fits(address, pattern)) => Nadeo::File,
        _ => return None,
    };
    is_plain(question, "-_.~%&=,[]").then_some(kind)
}

/// Whether an address is one of [`ORDERS`].
pub fn is_order(url: &str) -> bool {
    let asked = url.strip_prefix("https://").and_then(service);
    asked.is_some_and(|asked| ORDERS.iter().any(|pattern| fits(&asked, pattern)))
}

/// A question to one of the services, in the way of [`QUESTIONS`].
fn service(address: &str) -> Option<String> {
    SERVICES.iter().find_map(|(site, name)| Some(format!("{name}{}", address.strip_prefix(site)?)))
}

fn is_plain(text: &str, others: &str) -> bool {
    text.chars().all(|letter| letter.is_ascii_alphanumeric() || others.contains(letter))
}

fn fits(address: &str, pattern: &str) -> bool {
    let is_id = |part: &str| !part.is_empty() && !part.starts_with('.') && is_plain(part, "-_.");
    let (mut parts, mut wanted) = (address.split('/'), pattern.split('/'));
    loop {
        match (parts.next(), wanted.next()) {
            (None, None) => return true,
            (Some(part), Some(wanted)) if part == wanted || (wanted == "*" && is_id(part)) => {}
            _ => return false,
        }
    }
}

/// Write a text so that it can be a part of an address.
pub fn encode(text: &str) -> String {
    let encode = |byte: u8| match byte {
        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => char::from(byte).to_string(),
        _ => format!("%{byte:02X}"),
    };
    text.bytes().map(encode).collect()
}

/// Undo [`encode`].
pub fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        let digits = [char::from(rest.next()?), char::from(rest.next()?)];
        let [high, low] = digits.map(|digit| digit.to_digit(16));
        bytes.push((high? * 16 + low?) as u8);
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_own_server_gets_orders() {
        const LIVE: &str = "https://live-services.trackmania.nadeo.live/api/token";
        for path in ["channel/daily/join", "club/9/room/1/join", "club/9/tag"] {
            let url = format!("{LIVE}/{path}");
            assert!(is_order(&url) && nadeo(&url).is_none(), "{path}");
        }
        let others = ["channel/daily", "club/9/room/1/get-password", "club/../room/1/join", "club/9/pin"];
        for path in others {
            assert!(!is_order(&format!("{LIVE}/{path}")), "{path}");
        }
    }

    #[test]
    fn only_track_sites_are_reached() {
        for url in ["https://trackmania.exchange/api/maps?id=1", "https://images.mania.exchange/a.png"] {
            assert!(is_allowed(url), "{url}");
        }
        for url in [
            "http://trackmania.exchange/",
            "https://nottrackmania.exchange/",
            "https://trackmania.exchange.example.com/",
            "https://example.com/trackmania.exchange",
            "https://trackmania.exchange@example.com/",
            "https://example.com:1@trackmania.exchange/",
            "https://example.com\\.trackmania.exchange/",
        ] {
            assert!(!is_allowed(url), "{url}");
        }
    }

    #[test]
    fn only_harmless_questions_reach_nadeo() {
        const LIVE: &str = "https://live-services.trackmania.nadeo.live/api";
        let kind = |path: &str| nadeo(&format!("{LIVE}{path}"));
        assert_eq!(kind("/campaign/official?length=1&offset=0"), Some(Nadeo::Service));
        assert_eq!(kind("/token/leaderboard/group/Personal_Best/map/a-B_1/top"), Some(Nadeo::Service));
        assert_eq!(nadeo("https://core.trackmania.nadeo.live/maps/1-a/file"), Some(Nadeo::File));
        const CORE: &str = "https://prod.trackmania.core.nadeo.online";
        assert_eq!(nadeo(&format!("{CORE}/v2/mapRecords/by-account/?mapId=a")), Some(Nadeo::Core));
        assert_eq!(nadeo(&format!("{CORE}/accounts/clubTags/?accountIdList=a,b")), Some(Nadeo::Core));
        assert_eq!(nadeo("https://core.trackmania.nadeo.live/mapRecords/1-a/replay"), Some(Nadeo::File));
        for path in ["/v2/authentication/token/basic", "/v2/mapRecords/", "/mapRecords/a"] {
            assert_eq!(nadeo(&format!("{CORE}{path}")), None, "{path}");
        }
        for path in [
            "/token/club/1/room/2/get-password",
            "/token/club/1/room/2/join",
            "/token/club/1/member/2/delete",
            "/token/club//activity",
            "/token/club/../activity",
            "/campaign/official/",
            "/campaign/official?a=b#c",
            "/campaign/official?a=b c",
            "/token/campaign/official",
        ] {
            assert_eq!(kind(path), None, "{path}");
        }
        for url in [
            "http://meet.trackmania.nadeo.club/api/cups-of-the-day",
            "https://meet.trackmania.nadeo.club@example.com/api/cups-of-the-day",
            "https://meet.trackmania.nadeo.club:1/api/cups-of-the-day",
            "https://example.com/?meet.trackmania.nadeo.club/api/cups-of-the-day",
            "https://",
        ] {
            assert_eq!(nadeo(url), None, "{url}");
        }
        assert!(!is_allowed(&format!("{LIVE}/campaign/official")), "plugins could use the account");
    }

    #[test]
    fn addresses_survive_being_part_of_another() {
        assert_eq!(encode("a b&c/ü"), "a%20b%26c%2F%C3%BC");
        assert_eq!(decode("a%20b%26c%2F%C3%BC").as_deref(), Some("a b&c/ü"));
        assert_eq!(decode("%f"), None);
        assert_eq!(decode("%zz"), None);
    }
}
