//! Finds people in photos, and the parts that they consist of: hair, skin, eyes, and more.
//! Also finds the sky ([`find_sky`]).
//!
//! Three small neural networks run on this computer (ADR-045). They come with the app, see
//! `assets/people/README.md`. The first one finds faces, the second one the shape of the eyes
//! and the mouth, and the third one hair, skin, and clothes. A fourth one finds the sky
//! (ADR-048, `assets/sky/README.md`).
//!
//! Positions are fractions of the photo (0.0 to 1.0, origin top left), as in masks.

mod areas;
mod crop;
mod faces;
mod models;
mod owners;
mod shapes;
mod sky;

use lumenark_core::{MaskImage, PersonPart};
use lumenark_image::LinearImage;

use crate::areas::{Areas, Class};
use crate::crop::Picture;
use crate::faces::Face;
use crate::owners::Owners;
use crate::shapes::Canvas;

pub use crate::sky::find_sky;

/// Longer side of the masks.
pub const MASK_SIDE: u32 = 1536;

#[derive(Debug, Clone, thiserror::Error)]
pub enum PeopleError {
    #[error("Searching the photo failed: {0}")]
    Model(String),
}

/// Everything that was found in a photo.
pub struct People {
    size: [usize; 2],
    faces: Vec<Face>,
    areas: Areas,
    /// Who each pixel belongs to, if there are several people.
    owners: Option<Owners>,
}

/// Draws a part of a face.
type Paint = fn(&Face, &mut Canvas);

/// A small square picture of a face, to choose a person with.
pub struct Portrait {
    /// Where the face is in the photo.
    pub center: [f32; 2],
    pub side: usize,
    /// Red, green, and blue in rows, encoded as sRGB.
    pub pixels: Vec<u8>,
}

impl People {
    /// Look for people. `quarter_turns` is how often the photo has to be turned clockwise to
    /// be upright. This is slow.
    pub fn find(image: &LinearImage, quarter_turns: u8) -> Result<Self, PeopleError> {
        let picture = Picture::new(image, MASK_SIDE);
        let mut turns = quarter_turns % 4;
        let mut faces = faces::find(&picture, turns)?;
        if faces.is_empty() {
            // Not every photo of a person that lies down is turned.
            for other in [1, 3] {
                let found = faces::find(&picture, (quarter_turns + other) % 4)?;
                if !found.is_empty() {
                    (faces, turns) = (found, (quarter_turns + other) % 4);
                    break;
                }
            }
        }
        let areas = Areas::find(&picture, &faces, turns)?;
        let size = [picture.width, picture.height];
        let owners = Owners::find(&picture, &areas, &faces);
        Ok(Self {
            size,
            faces,
            areas,
            owners,
        })
    }

    /// One picture for each face, from left to right.
    pub fn portraits(&self) -> impl Iterator<Item = Portrait> {
        self.faces.iter().map(|face| Portrait {
            center: [0, 1].map(|axis| face.center[axis] / self.size[axis] as f32),
            side: faces::PORTRAIT_SIDE,
            pixels: face.portrait.clone(),
        })
    }

    /// The number of the face that is closest to a position.
    pub fn closest(&self, position: [f32; 2]) -> Option<usize> {
        let distance = |face: &Face| {
            let [x, y] =
                [0, 1].map(|axis| position[axis] * self.size[axis] as f32 - face.center[axis]);
            x.hypot(y)
        };
        let faces = self.faces.iter().enumerate();
        let closest = faces.min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)));
        closest.map(|(number, _)| number)
    }

    /// Select parts of the people whose faces are closest to `chosen`, or of everyone if it is
    /// empty. `None` if the photo has none of these parts.
    pub fn mask(&self, parts: &[PersonPart], chosen: &[[f32; 2]]) -> Option<MaskImage> {
        /// Smaller areas are mistakes. As a part of the photo.
        const LEAST: f32 = 4e-6;

        let mut chosen: Vec<_> = chosen.iter().filter_map(|at| self.closest(*at)).collect();
        if chosen.is_empty() {
            chosen = (0..self.faces.len()).collect();
        }
        let is_everyone = chosen.len() == self.faces.len();
        let [width, height] = self.size;
        let mut result = vec![0.0_f32; width * height];
        for part in parts {
            let mut values = self.part(*part, &chosen);
            if let Some(owners) = self.owners.as_ref().filter(|_| !is_everyone) {
                for (index, value) in values.iter_mut().enumerate().filter(|(_, v)| **v > 0.0) {
                    *value *= owners.share(&chosen, [index % width, index / width]);
                }
            }
            for (result, value) in result.iter_mut().zip(values) {
                // Edges between two selected parts are not visible.
                *result = (*result + value).min(1.0);
            }
        }
        if result.iter().sum::<f32>() < LEAST * result.len() as f32 {
            return None;
        }
        let values = result.into_iter().map(stored).collect();
        MaskImage::new(width as u32, height as u32, values)
    }

    fn part(&self, part: PersonPart, chosen: &[usize]) -> Vec<f32> {
        let areas = &self.areas;
        let sum = |classes: &[Class]| areas.sum(classes);
        match part {
            PersonPart::Person => sum(&Class::ALL),
            PersonPart::Hair => sum(&[Class::Hair]),
            PersonPart::BodySkin => sum(&[Class::BodySkin]),
            PersonPart::Clothes => sum(&[Class::Clothes]),
            PersonPart::Head => {
                let mut head = sum(&[Class::Hair, Class::FaceSkin]);
                let worn: [(_, Paint); 2] = [
                    (Class::Clothes, Face::area_above_eyes),
                    (Class::Other, Face::area_above_chin),
                ];
                for (class, area) in worn {
                    let things = sum(&[class]).into_iter().zip(self.draw(chosen, area));
                    for (head, (thing, area)) in head.iter_mut().zip(things) {
                        *head = (*head + thing * area).min(1.0);
                    }
                }
                head
            }
            PersonPart::FaceSkin => {
                // Of everyone, because the mask is limited to the chosen people anyway.
                let everyone: Vec<_> = (0..self.faces.len()).collect();
                let features = self.draw(&everyone, Face::features);
                let skin = sum(&[Class::FaceSkin]).into_iter().zip(features);
                skin.map(|(skin, feature)| skin * (1.0 - feature)).collect()
            }
            PersonPart::Eyes => self.feature(chosen, Face::eyes),
            PersonPart::Irises => self.feature(chosen, Face::irises),
            PersonPart::Eyebrows => self.feature(chosen, Face::eyebrows),
            PersonPart::Lips => self.feature(chosen, Face::lips),
            PersonPart::Teeth => self.feature(chosen, Face::teeth),
        }
    }

    fn draw(&self, chosen: &[usize], paint: Paint) -> Vec<f32> {
        let mut canvas = Canvas::new(self.size);
        for number in chosen {
            paint(&self.faces[*number], &mut canvas);
        }
        canvas.values
    }

    /// Something in the face, without what hides it, such as hands.
    fn feature(&self, chosen: &[usize], paint: Paint) -> Vec<f32> {
        let drawn = self.draw(chosen, paint);
        // Glasses do not hide eyes.
        let visible = self.areas.sum(&[Class::FaceSkin, Class::Other]);
        let visible = visible.into_iter().map(|value| (value * 1.5).min(1.0));
        drawn.into_iter().zip(visible).map(|(a, b)| a * b).collect()
    }
}

/// Few different values are shorter when they are stored, and look the same.
fn stored(value: f32) -> u8 {
    const STEPS: f32 = 51.0;

    ((value * STEPS).round() * (255.0 / STEPS)) as u8
}

#[cfg(test)]
mod tests;
