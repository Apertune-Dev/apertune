//! Finds the sky, without its reflections.

use lumenark_core::MaskImage;
use lumenark_image::{LinearImage, follow_edges};

use crate::crop::{Crop, Picture};
use crate::faces::run_all;
use crate::models::SKY;
use crate::{MASK_SIDE, PeopleError, stored};

/// Pixels that the network expects in both directions.
const SIDE: usize = 256;
/// Pixels that it returns.
const RESULT: usize = 128;

/// How likely each part of a crop is sky, as the network sees it.
struct Look {
    crop: Crop,
    sky: Vec<f32>,
}

/// Select the sky above the horizon. `quarter_turns` is how often the photo has to be turned
/// clockwise to be upright. `None` if there is no sky. This is slow.
pub fn find_sky(image: &LinearImage, quarter_turns: u8) -> Result<Option<MaskImage>, PeopleError> {
    /// Smaller areas are mistakes. As a part of the photo.
    const LEAST: f32 = 0.003;

    let picture = Picture::new(image, MASK_SIDE);
    let whole = Look::new(&picture, picture.whole(quarter_turns))?;
    // Closer at the edges, where the first look is not exact.
    let crops: Vec<_> = whole.closer();
    let looks = run_all(&crops, |crop| Look::new(&picture, *crop))?;

    let count = picture.width * picture.height;
    let places = (0..count).map(|i| [i % picture.width, i / picture.width]);
    let places = places.map(|place| place.map(|i| i as f32 + 0.5));
    let mut sky: Vec<f32> = places.map(|at| combined(&whole, &looks, at)).collect();
    keep_above_horizon(&mut sky, &picture, &whole.crop);
    if sky.iter().filter(|value| **value > 0.5).count() as f32 <= LEAST * count as f32 {
        return Ok(None);
    }

    // The sky is blue or bright, and what is in front of it is mostly neither.
    let guide = picture.pixels.iter();
    let guide: Vec<f32> = guide.map(|[r, g, b]| r * 0.1 + g * 0.3 + b * 0.6).collect();
    let finest = crops.first().map_or(whole.crop.side, |crop| crop.side);
    let radius = (finest / RESULT as f32 * 1.5).round().max(1.0) as usize;
    let sky = follow_edges(&guide, &sky, picture.width, radius);
    let values = sky.into_iter().map(|value| stored(clear(value))).collect();
    Ok(MaskImage::new(
        picture.width as u32,
        picture.height as u32,
        values,
    ))
}

/// Almost nothing and almost everything are noise.
fn clear(value: f32) -> f32 {
    ((value - 0.15) / 0.7).clamp(0.0, 1.0)
}

impl Look {
    fn new(picture: &Picture, crop: Crop) -> Result<Self, PeopleError> {
        let results = SKY.run(&crop.cut(picture, SIDE))?;
        let sky = results.into_iter().next();
        let sky = sky.filter(|sky| sky.len() == RESULT * RESULT);
        let sky = sky.ok_or_else(|| PeopleError::Model("unexpected results".into()))?;
        Ok(Self { crop, sky })
    }

    /// The value at a position in the crop, between the pixels (bilinear).
    fn at(&self, position: [f32; 2]) -> f32 {
        let last = (RESULT - 1) as f32;
        let [x, y] = position.map(|part| (part * RESULT as f32 - 0.5).clamp(0.0, last));
        let (left, top) = (x as usize, y as usize);
        let (right, bottom) = ((left + 1).min(RESULT - 1), (top + 1).min(RESULT - 1));
        let row = |y: usize| {
            let [a, b] = [left, right].map(|x| self.sky[y * RESULT + x]);
            a + (b - a) * (x - left as f32)
        };
        row(top) + (row(bottom) - row(top)) * (y - top as f32)
    }

    /// Overlapping parts with half the size that have an edge of the sky.
    fn closer(&self) -> Vec<Crop> {
        const STEPS: usize = 3;

        let half = RESULT / 2;
        let step = (RESULT - half) / (STEPS - 1);
        let parts = (0..STEPS).flat_map(|row| (0..STEPS).map(move |column| [column, row]));
        let has_edge = |[left, top]: &[usize; 2]| {
            let rows = (*top..top + half).map(|y| &self.sky[y * RESULT + left..][..half]);
            let values = rows.flatten();
            let (least, most) = values.fold((1.0_f32, 0.0_f32), |(least, most), value| {
                (least.min(*value), most.max(*value))
            });
            most > 0.3 && least < 0.7
        };
        parts
            .map(|part| part.map(|i| i * step))
            .filter(has_edge)
            .map(|corner| Crop {
                center: self
                    .crop
                    .to_photo(corner.map(|i| (i + half / 2) as f32 / RESULT as f32)),
                side: self.crop.side / 2.0,
                angle: self.crop.angle,
            })
            .collect()
    }
}

/// The closer looks decide at the edges, and the first one everywhere else, because it saw
/// everything.
fn combined(whole: &Look, looks: &[Look], at: [f32; 2]) -> f32 {
    /// Part of a crop at its edges where it slowly replaces the rest.
    const EDGE: f32 = 0.15;
    /// How far from an edge the closer looks count, as a part of the photo.
    const NEAR: f32 = 0.025;

    let place = whole.crop.to_crop(at);
    let rough = whole.at(place);
    let around = [[-NEAR, 0.0], [NEAR, 0.0], [0.0, -NEAR], [0.0, NEAR]];
    let around = around.map(|[x, y]| whole.at([place[0] + x, place[1] + y]));
    let least = around.iter().copied().fold(rough, f32::min);
    let most = around.iter().copied().fold(rough, f32::max);
    // 1 where the first look changes from one side to the other.
    let near = ((most - least) * 2.0 - 0.2).clamp(0.0, 1.0);
    if near == 0.0 {
        return rough;
    }
    let (mut sum, mut weights) = (0.0, 0.0);
    for look in looks {
        let place = look.crop.to_crop(at);
        let inside = place.map(|part| part.min(1.0 - part));
        let weight = (inside[0].min(inside[1]) / EDGE).clamp(0.0, 1.0);
        if weight > 0.0 {
            sum += look.at(place) * weight;
            weights += weight;
        }
    }
    if weights == 0.0 {
        return rough;
    }
    let share = near * weights.min(1.0);
    rough + (sum / weights - rough) * share
}

/// Remove areas that lie below the sky, because these are reflections in water or windows.
fn keep_above_horizon(sky: &mut [f32], picture: &Picture, whole: &Crop) {
    let areas = areas(sky, picture.width, |[x, y]| {
        whole.to_crop([x as f32 + 0.5, y as f32 + 0.5])[1]
    });
    // Large, and near the top.
    let weight = |area: &Area| area.members.len() as f32 * (1.0 - area.middle).max(0.0);
    let Some(main) = areas.iter().max_by(|a, b| weight(a).total_cmp(&weight(b))) else {
        return;
    };
    let below = areas.iter().filter(|area| area.middle > main.lowest);
    for index in below.flat_map(|area| &area.members) {
        sky[*index] = 0.0;
    }
}

/// Pixels that are connected.
struct Area {
    members: Vec<usize>,
    /// From the top (0.0) to the bottom (1.0) of the upright photo.
    middle: f32,
    lowest: f32,
}

fn areas(sky: &[f32], width: usize, height_of: impl Fn([usize; 2]) -> f32) -> Vec<Area> {
    /// Also the faint surroundings, so that nothing of a reflection stays.
    const FAINT: f32 = 0.2;

    let mut is_open: Vec<bool> = sky.iter().map(|value| *value > FAINT).collect();
    let mut areas = Vec::new();
    for start in 0..sky.len() {
        if !std::mem::take(&mut is_open[start]) {
            continue;
        }
        let mut members = vec![start];
        let (mut sum, mut lowest) = (0.0_f64, 0.0_f32);
        let mut next = 0;
        while let Some(index) = members.get(next).copied() {
            next += 1;
            let (x, y) = (index % width, index / width);
            let height = height_of([x, y]);
            sum += f64::from(height);
            lowest = lowest.max(height);
            let neighbors = [
                (x > 0).then(|| index - 1),
                (x + 1 < width).then_some(index + 1),
                index.checked_sub(width),
                (index + width < sky.len()).then_some(index + width),
            ];
            for neighbor in neighbors.into_iter().flatten() {
                if std::mem::take(&mut is_open[neighbor]) {
                    members.push(neighbor);
                }
            }
        }
        areas.push(Area {
            middle: (sum / members.len() as f64) as f32,
            members,
            lowest,
        });
    }
    areas
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: [usize; 2] = [40, 60];

    /// Which rows are still selected after removing what is below the horizon.
    fn kept(selected: impl Fn(usize, usize) -> bool, quarter_turns: u8) -> Vec<usize> {
        let [width, height] = SIZE;
        let picture = Picture {
            width,
            height,
            pixels: vec![[0.5; 3]; width * height],
        };
        let mut sky: Vec<_> = (0..width * height)
            .map(|i| f32::from(u8::from(selected(i % width, i / width))))
            .collect();
        keep_above_horizon(&mut sky, &picture, &picture.whole(quarter_turns));
        let rows = sky.chunks(width).enumerate();
        rows.filter(|(_, row)| row.contains(&1.0))
            .map(|(row, _)| row)
            .collect()
    }

    #[test]
    fn test_reflections_are_removed() {
        // The reflection is larger than the sky.
        let lake = |_, y| y < 15 || (y >= 25 && y < 50);
        assert_eq!(kept(lake, 0), (0..15).collect::<Vec<_>>());
        // The top is at the bottom of a photo that has to be turned twice.
        assert_eq!(kept(lake, 2), (25..50).collect::<Vec<_>>());
    }

    #[test]
    fn test_sky_between_branches_stays() {
        let holes = |x: usize, y: usize| y < 30 && x != 12 && !(x > 12 && y == 20);
        assert_eq!(kept(holes, 0), (0..30).collect::<Vec<_>>());
        assert_eq!(kept(|_, _| false, 0), [] as [usize; 0]);
    }
}
