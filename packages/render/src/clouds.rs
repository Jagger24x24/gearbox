//! Places the puffs of the clouds, as `Clouds::UpdateInstances` in the game does.

use bytemuck::{Pod, Zeroable};
use gearbox_packs::visual::{Cloud, Clouds};
use glam::{Vec2, Vec3};

/// The models stand on a square grid with this many along each side.
const SIDE: usize = 4;
/// How far apart they are, which `Clouds.PlugClouds.Gbx` sets.
const SPACING: f32 = 16000.0;

/// `Puff` in the shader. The position starts at the eye.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct RawPuff {
    pub position: [f32; 3],
    pub height: f32,
    /// The middle of the whole cloud and half of its size.
    pub center: [f32; 3],
    pub shape: f32,
    pub reach: [f32; 3],
    pub aspect: f32,
}

pub struct CloudField {
    clouds: Vec<Cloud>,
    middle: Vec2,
    heights: Vec<[f32; 2]>,
    speed: f32,
}

impl CloudField {
    pub fn new(clouds: &Clouds) -> Self {
        Self {
            clouds: clouds.clouds.clone(),
            middle: clouds.middle.into(),
            heights: clouds.heights.clone(),
            speed: clouds.speed,
        }
    }

    pub fn count(&self) -> usize {
        self.clouds.iter().map(|cloud| cloud.puffs.len()).sum()
    }

    /// All puffs after the wind blew for some `seconds`, the farthest first.
    pub fn puffs(&self, seconds: f32, eye: Vec3) -> Vec<RawPuff> {
        let mut puffs = Vec::with_capacity(self.count());
        for cloud in &self.clouds {
            let corner = grid_place(cloud.model, self.speed * seconds);
            let center = corner + Vec3::from(cloud.center);
            let rise = height(&self.heights, Vec2::new(center.x, center.z).distance(self.middle));
            puffs.extend(cloud.puffs.iter().map(|puff| {
                let position = corner + Vec3::from(puff.position) + Vec3::Y * rise - eye;
                RawPuff {
                    position: position.into(),
                    height: puff.height,
                    center: (center + Vec3::Y * rise - eye).into(),
                    shape: puff.shape as f32,
                    reach: cloud.reach,
                    aspect: puff.aspect,
                }
            }));
        }
        let distance = |puff: &RawPuff| Vec3::from(puff.position).length_squared();
        puffs.sort_by(|a, b| distance(b).total_cmp(&distance(a)));
        puffs
    }
}

/// The grid lies around the corner of the map. What the wind blows over one side comes back on the other.
fn grid_place(model: usize, blown: f32) -> Vec3 {
    let all = SIDE as f32 * SPACING;
    let along = |place: usize| (place as f32 - SIDE as f32 / 2.0) * SPACING;
    let wrapped = (along(model / SIDE) - blown + all / 2.0).rem_euclid(all) - all / 2.0;
    Vec3::new(along(model % SIDE), 0.0, wrapped)
}

fn height(heights: &[[f32; 2]], distance: f32) -> f32 {
    let after = heights.iter().position(|point| point[0] > distance).unwrap_or(heights.len());
    match (after.checked_sub(1).map(|i| heights[i]), heights.get(after)) {
        (Some([x0, y0]), Some([x1, y1])) => y0 + (y1 - y0) * (distance - x0) / (x1 - x0),
        (Some([_, y]), None) | (None, Some(&[_, y])) => y,
        (None, None) => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clouds_blow_over_the_edge_to_the_other_side() {
        assert_eq!(grid_place(0, 0.0), Vec3::new(-32000.0, 0.0, -32000.0));
        assert_eq!(grid_place(0, 1000.0).z, 31000.0);
        assert_eq!(grid_place(15, 0.0), Vec3::new(16000.0, 0.0, 16000.0));
        assert_eq!(grid_place(5, 64000.0), grid_place(5, 0.0));
    }

    #[test]
    fn far_clouds_have_other_heights() {
        let heights = [[0.0, 2500.0], [5000.0, 2500.0], [30000.0, -1000.0]];
        assert_eq!(height(&heights, 3000.0), 2500.0);
        assert_eq!(height(&heights, 17500.0), 750.0);
        assert_eq!(height(&heights, 90000.0), -1000.0);
    }

    #[test]
    fn near_puffs_cover_far_ones() {
        let puff = |x: f32| gearbox_packs::visual::Puff {
            position: [x, 0.0, 0.0],
            height: 100.0,
            shape: 0,
            aspect: 1.0,
        };
        let cloud = Cloud {
            model: 10,
            center: [0.0; 3],
            reach: [1.0; 3],
            puffs: vec![puff(10.0), puff(900.0), puff(50.0)],
        };
        let field =
            CloudField { clouds: vec![cloud], middle: Vec2::ZERO, heights: vec![[0.0, 2000.0]], speed: 0.0 };
        let puffs = field.puffs(0.0, Vec3::new(0.0, 2000.0, 0.0));
        assert_eq!(puffs.iter().map(|puff| puff.position[0]).collect::<Vec<_>>(), [900.0, 50.0, 10.0]);
    }
}
