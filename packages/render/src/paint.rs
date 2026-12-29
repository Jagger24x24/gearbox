//! The color a player picks for the cars that have no skins of their own.

/// The paint of a hue from 0 to 1, a little duller than light. Pictures of the game show the same hue from
/// every side, although the packs have a table of hues that shift.
pub fn paint(hue: f32) -> [f32; 3] {
    rgb(hue).map(|share| 0.1 + 0.78 * share)
}

/// The brightest color of a hue from 0 to 1.
pub fn rgb(hue: f32) -> [f32; 3] {
    [0.0, 2.0 / 3.0, 1.0 / 3.0]
        .map(|offset| (((hue + offset).fract() * 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hues_go_around_from_red_to_red() {
        let close = |hue, color: [f32; 3]| rgb(hue).iter().zip(color).all(|(a, b)| (a - b).abs() < 1e-4);
        assert!(close(0.0, [1.0, 0.0, 0.0]) && close(1.0 / 3.0, [0.0, 1.0, 0.0]));
        assert!(close(2.0 / 3.0, [0.0, 0.0, 1.0]) && close(5.0 / 6.0, [1.0, 0.0, 1.0]));
        assert!(close(1.0, rgb(0.0)));
    }
}
