//! Points an even distance apart around a track, to keep the light that arrives there.

use std::sync::atomic::{AtomicBool, Ordering};

use glam::{IVec3, UVec3, Vec3};

use crate::sight::{Bounds, Obstacles};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Grid {
    /// Where the first point is, and the distance between two.
    pub corner: Vec3,
    pub step: f32,
    /// How many points there are. Along x first, then y, then z.
    pub size: UVec3,
}

/// The step in tenths more, as often as it takes to make it so many times as large.
fn coarser(step: f32, times: f32) -> f32 {
    const MORE: f32 = 1.1;
    step * MORE.powi((times.ln() / MORE.ln()).ceil().max(0.0) as i32)
}

impl Grid {
    /// All of an area, with at most so many points along each side.
    pub(crate) fn around(area: Bounds, step: f32, most_along: u32) -> Self {
        let longest = (area.most - area.least).max_element();
        Self::with_step(area, coarser(step, longest / (most_along - 2) as f32 / step))
    }

    fn with_step(area: Bounds, step: f32) -> Self {
        let size = ((area.most - area.least) / step).ceil().as_uvec3() + 1;
        Self { corner: area.least, step, size }
    }

    /// The same or a coarser grid, with at most so many points.
    pub(crate) fn with_most_count(mut self, area: Bounds, most: usize) -> Self {
        while self.count() > most {
            self = Self::with_step(area, coarser(self.step, 1.01));
        }
        self
    }

    /// The same or a coarser grid, for which `find` gives no more than so many points.
    pub(crate) fn with_most(
        mut self,
        area: Bounds,
        most: usize,
        find: impl Fn(&Self) -> Vec<usize>,
    ) -> (Self, Vec<usize>) {
        loop {
            let found = find(&self);
            if found.len() <= most {
                return (self, found);
            }
            // Points along surfaces are fewer by the square of the distance.
            let times = (found.len() as f32 / most as f32).sqrt().max(1.01);
            self = Self::with_step(area, coarser(self.step, times));
        }
    }

    pub fn count(&self) -> usize {
        self.size.as_u64vec3().element_product() as usize
    }

    pub fn position(&self, index: usize) -> Vec3 {
        self.corner + self.place(index).as_vec3() * self.step
    }

    /// The point nearest to a position, if it is on the grid.
    pub fn nearest(&self, position: Vec3) -> Option<usize> {
        let at = ((position - self.corner) / self.step).round();
        let is_beside = at.min_element() < 0.0 || at.cmpge(self.size.as_vec3()).any();
        (!is_beside).then(|| self.index(at.as_uvec3()))
    }

    /// The up to six points next to one.
    pub fn beside(&self, index: usize) -> impl Iterator<Item = usize> {
        let at = self.place(index).as_ivec3();
        [IVec3::X, IVec3::NEG_X, IVec3::Y, IVec3::NEG_Y, IVec3::Z, IVec3::NEG_Z]
            .into_iter()
            .map(move |way| at + way)
            .filter(|there| there.min_element() >= 0 && there.cmplt(self.size.as_ivec3()).all())
            .map(|there| self.index(there.as_uvec3()))
    }

    /// The points that surfaces take their light from.
    pub(crate) fn near_surfaces(&self, obstacles: &Obstacles, area: Bounds) -> Vec<usize> {
        let is_near: Vec<_> = (0..self.size.element_product()).map(|_| AtomicBool::new(false)).collect();
        obstacles.each_built_triangle(|triangle| {
            let bounds = triangle.iter().copied().fold(Bounds::EMPTY, Bounds::with);
            if !area.meets(bounds) {
                return;
            }
            let bounds = area.common(bounds);
            // The shader looks one step away from a surface, between the points there.
            let first = ((bounds.least - self.corner) / self.step - 1.0).floor().max(Vec3::ZERO).as_uvec3();
            let last = ((bounds.most - self.corner) / self.step + 1.0).ceil().as_uvec3().min(self.size - 1);
            let normal = (triangle[1] - triangle[0]).cross(triangle[2] - triangle[0]).normalize_or_zero();
            for (z, y, x) in (first.z..=last.z)
                .flat_map(|z| (first.y..=last.y).map(move |y| (z, y)))
                .flat_map(|(z, y)| (first.x..=last.x).map(move |x| (z, y, x)))
            {
                let at = UVec3::new(x, y, z);
                let away = (self.corner + at.as_vec3() * self.step - triangle[0]).dot(normal);
                if away.abs() <= self.step * 2.0 {
                    is_near[self.index(at)].store(true, Ordering::Relaxed);
                }
            }
        });
        (0..is_near.len()).filter(|&index| is_near[index].load(Ordering::Relaxed)).collect()
    }

    pub fn index(&self, at: UVec3) -> usize {
        ((at.z * self.size.y + at.y) * self.size.x + at.x) as usize
    }

    fn place(&self, index: usize) -> UVec3 {
        let index = index as u32;
        let row = index / self.size.x;
        UVec3::new(index % self.size.x, row % self.size.y, row / self.size.y)
    }
}
