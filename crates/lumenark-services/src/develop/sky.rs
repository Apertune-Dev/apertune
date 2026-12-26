//! Finds the sky in a photo, and turns it into a mask.

use std::sync::Arc;

use lumenark_core::{EditGraph, LensCorrection, MaskShape, Repair};
use lumenark_image::Photo;
use lumenark_people::{MASK_SIDE, find_sky};

use crate::develop::session::ImageSession;
use crate::error::ServiceError;

/// Finds the sky, which can run on another thread.
pub struct SkySearch {
    photo: Arc<Photo>,
    lens: LensCorrection,
    repairs: Vec<Repair>,
    quarter_turns: u8,
}

impl SkySearch {
    pub(crate) fn new(photo: Arc<Photo>, graph: &EditGraph) -> Self {
        Self {
            photo,
            lens: graph.lens.clone(),
            repairs: graph.repairs.clone(),
            quarter_turns: graph.geometry.quarter_turns,
        }
    }

    /// The mask of the sky above the horizon. This is slow.
    pub fn run(self) -> Result<MaskShape, ServiceError> {
        let image = self.photo.corrected(&self.lens, &self.repairs, MASK_SIDE)?;
        let sky = find_sky(&image, self.quarter_turns)?;
        Ok(MaskShape::Sky {
            image: sky.ok_or(ServiceError::NoSky)?.into(),
        })
    }
}

impl ImageSession {
    /// Prepare to find the sky in this photo.
    pub fn sky_search(&self) -> SkySearch {
        SkySearch::new(Arc::clone(&self.photo), &self.graph)
    }
}
