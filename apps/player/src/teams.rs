//! The teams the game gives to players who share a computer, from its own list.

use std::hash::{BuildHasher, Hasher, RandomState};

use crate::hud::Color;

#[derive(Debug, PartialEq, Eq)]
pub struct Team {
    pub name: &'static str,
    /// The picture's folder and file.
    pub logo: [&'static str; 2],
    pub color: Color,
    /// What is written on the color is black and not white.
    is_light: bool,
    /// The numbers of the teams in its style that look alike.
    similar: &'static [usize],
}

impl Team {
    pub fn foreground(&self) -> Color {
        if self.is_light { [0, 0, 0, 255] } else { [255; 4] }
    }
}

/// Choose teams of one style at random, of which no two look alike as long as there are enough.
pub fn choose(count: usize) -> Vec<&'static Team> {
    let random = |below: usize| RandomState::new().build_hasher().finish() as usize % below;
    let style = &STYLES[random(STYLES.len())];
    let mut left: Vec<usize> = (0..style.len()).collect();
    let mut later = Vec::new();
    let mut chosen = Vec::new();
    while chosen.len() < count.min(style.len()) {
        if left.is_empty() {
            left.append(&mut later);
        }
        let team = left.swap_remove(random(left.len()));
        chosen.push(&style[team]);
        later.extend(left.extract_if(.., |other| style[team].similar.contains(other)));
    }
    chosen
}

const fn team(
    name: &'static str,
    logo: [&'static str; 2],
    [red, green, blue]: [u8; 3],
    is_light: bool,
    similar: &'static [usize],
) -> Team {
    Team { name, logo, color: [red, green, blue, 255], is_light, similar }
}

#[rustfmt::skip]
const STYLES: [[Team; 20]; 3] = [
    [
        team("Flamingo", ["Animals", "flamingo"], [255, 102, 255], false, &[1]),
        team("Pig", ["Animals", "pig"], [255, 102, 153], false, &[0]),
        team("Clown Fish", ["Animals", "clown_fish"], [255, 102, 0], false, &[3]),
        team("Fox", ["Animals", "fox"], [255, 153, 0], false, &[2]),
        team("Octopus", ["Animals", "octopus"], [204, 51, 153], false, &[5]),
        team("Butterfly", ["Animals", "butterfly"], [102, 0, 102], false, &[4]),
        team("Crocodile", ["Animals", "crocodile"], [51, 153, 0], false, &[7]),
        team("Grasshopper", ["Animals", "grasshopper"], [0, 204, 0], false, &[6]),
        team("Ladybug", ["Animals", "ladybug"], [153, 0, 0], false, &[9]),
        team("Macaw Parrot", ["Animals", "macaw_parrot"], [255, 0, 0], false, &[8]),
        team("Giraffe", ["Animals", "giraffe"], [242, 191, 76], true, &[11]),
        team("Bee", ["Animals", "bee"], [255, 255, 0], true, &[10]),
        team("Dolphin", ["Animals", "dolphin"], [51, 153, 255], false, &[13]),
        team("Peafowl", ["Animals", "peafowl"], [0, 0, 255], false, &[12]),
        team("Kangaroo", ["Animals", "kangaroo"], [166, 74, 20], false, &[15]),
        team("Monkey", ["Animals", "monkey"], [102, 51, 0], false, &[14]),
        team("Panda", ["Animals", "panda"], [0, 0, 0], false, &[17]),
        team("Zebra", ["Animals", "zebra"], [0, 0, 0], false, &[16]),
        team("Rabbit", ["Animals", "rabbit"], [204, 204, 204], true, &[19]),
        team("Polar Bear", ["Animals", "polar_bear"], [255, 255, 255], true, &[18]),
    ],
    [
        team("Apple", ["Fruits", "apple"], [26, 246, 0], true, &[1, 11]),
        team("Avocado", ["Fruits", "avocado"], [183, 255, 114], true, &[0, 11]),
        team("Banana", ["Fruits", "banana"], [255, 211, 49], true, &[13, 17]),
        team("Blackberry", ["Fruits", "blackberry"], [49, 34, 64], false, &[]),
        team("Blueberry", ["Fruits", "blueberry"], [55, 65, 182], false, &[]),
        team("Cherry", ["Fruits", "cherry"], [198, 0, 76], false, &[18, 19]),
        team("Coconut", ["Fruits", "coconut"], [206, 135, 81], true, &[7]),
        team("Date", ["Fruits", "date"], [199, 84, 0], false, &[6]),
        team("Dragon Fruit", ["Fruits", "dragon_fruit"], [248, 46, 147], false, &[12]),
        team("Fig", ["Fruits", "fig"], [124, 55, 162], false, &[10]),
        team("Grape", ["Fruits", "grape"], [89, 33, 176], false, &[9]),
        team("Kiwi", ["Fruits", "kiwi"], [176, 216, 0], true, &[0, 1]),
        team("Litchi", ["Fruits", "litchi"], [223, 100, 133], false, &[8]),
        team("Mango", ["Fruits", "mango"], [255, 195, 0], true, &[2, 17]),
        team("Orange", ["Fruits", "orange"], [240, 91, 0], false, &[15]),
        team("Papaya", ["Fruits", "papaya"], [244, 139, 0], false, &[14]),
        team("Peach", ["Fruits", "peach"], [255, 163, 140], true, &[]),
        team("Pineapple", ["Fruits", "pineapple"], [255, 215, 74], true, &[2, 13]),
        team("Strawberry", ["Fruits", "strawberry"], [217, 0, 44], false, &[5, 19]),
        team("Watermelon", ["Fruits", "watermelon"], [255, 0, 73], false, &[5, 18]),
    ],
    [
        team("American Football", ["Sports", "AmericanFootball"], [84, 59, 38], false, &[]),
        team("Archery", ["Sports", "Archery"], [255, 201, 36], true, &[18]),
        team("Badminton", ["Sports", "Badminton"], [0, 166, 255], true, &[10, 16]),
        team("Baseball", ["Sports", "Baseball"], [176, 143, 115], false, &[5, 19]),
        team("Basketball", ["Sports", "Basketball"], [217, 92, 64], false, &[6]),
        team("Bowling", ["Sports", "Bowling"], [240, 184, 122], true, &[3, 19]),
        team("Boxing", ["Sports", "Boxing"], [227, 64, 56], true, &[4]),
        team("Fencing", ["Sports", "Fencing"], [161, 161, 161], true, &[11, 15]),
        team("Football", ["Sports", "Football"], [51, 199, 43], true, &[12, 13]),
        team("Golf", ["Sports", "Golf"], [255, 87, 161], true, &[]),
        team("Hockey", ["Sports", "Hockey"], [64, 245, 255], true, &[2, 16]),
        team("Ice Skating", ["Sports", "IceSkating"], [212, 250, 255], true, &[7, 15]),
        team("Pool", ["Sports", "Pool"], [23, 87, 20], false, &[8, 13]),
        team("Rugby", ["Sports", "Rugby"], [41, 128, 36], false, &[8, 12]),
        team("Skateboard", ["Sports", "Skateboard"], [153, 76, 240], false, &[]),
        team("Ski", ["Sports", "Ski"], [250, 250, 250], true, &[7, 11]),
        team("Surf", ["Sports", "Surf"], [0, 79, 255], false, &[2, 10]),
        team("Table Tennis", ["Sports", "TableTennis"], [255, 138, 41], true, &[]),
        team("Tennis", ["Sports", "Tennis"], [245, 255, 0], true, &[1]),
        team("Volleyball", ["Sports", "Volleyball"], [255, 240, 184], true, &[3, 5]),
    ],
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eight_teams_never_look_alike() {
        for _ in 0..200 {
            let teams = choose(8);
            assert_eq!(teams.len(), 8);
            let style = STYLES.iter().find(|style| style.contains(teams[0])).unwrap();
            for (index, team) in teams.iter().enumerate() {
                let others = teams.iter().enumerate().filter(|(other, _)| *other != index);
                assert!(others.clone().all(|(_, other)| other.name != team.name));
                let looks_alike = |other: &Team| team.similar.iter().any(|&place| style[place] == *other);
                assert!(!others.into_iter().any(|(_, other)| looks_alike(other)));
            }
        }
    }
}
