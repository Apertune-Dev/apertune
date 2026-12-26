//! Runs the neural networks.

use std::sync::{Arc, OnceLock};

use tract_onnx::prelude::*;

use crate::PeopleError;
use crate::crop::Pixels;

pub struct Model {
    data: &'static [u8],
    /// Red, green, and blue are given from here to 1.
    lowest: f32,
    /// Preparing takes a moment, so it happens once.
    runnable: OnceLock<Result<Arc<TypedRunnableModel>, PeopleError>>,
}

pub static FACES: Model = Model::new(include_bytes!("../../../assets/people/faces.onnx"), -1.0);
pub static LANDMARKS: Model =
    Model::new(include_bytes!("../../../assets/people/landmarks.onnx"), 0.0);
pub static PARTS: Model = Model::new(include_bytes!("../../../assets/people/parts.onnx"), 0.0);
pub static SKY: Model = Model::new(include_bytes!("../../../assets/sky/sky.onnx"), 0.0);

fn failed(error: impl std::fmt::Display) -> PeopleError {
    PeopleError::Model(format!("{error:#}"))
}

impl Model {
    const fn new(data: &'static [u8], lowest: f32) -> Self {
        Self {
            data,
            lowest,
            runnable: OnceLock::new(),
        }
    }

    fn prepare(&self) -> Result<Arc<TypedRunnableModel>, PeopleError> {
        let mut data = self.data;
        let model = tract_onnx::onnx()
            .model_for_read(&mut data)
            .map_err(failed)?;
        let model = model.into_optimized().map_err(failed)?;
        model.into_runnable().map_err(failed)
    }

    /// Results for a square picture, in the order of the network.
    pub fn run(&self, pixels: &Pixels) -> Result<Vec<Vec<f32>>, PeopleError> {
        let model = self.runnable.get_or_init(|| self.prepare()).as_ref();
        let model = model.map_err(Clone::clone)?;
        let values = pixels.values.as_flattened().iter();
        let values: Vec<f32> = values
            .map(|value| self.lowest + value * (1.0 - self.lowest))
            .collect();
        let shape = [1, pixels.side, pixels.side, 3];
        let input = Tensor::from_shape(&shape, &values).map_err(failed)?;
        let outputs = model.run(tvec!(input.into_tvalue())).map_err(failed)?;
        let read = |output: &TValue| {
            let values = output.to_plain_array_view::<f32>().map_err(failed)?;
            Ok(values.iter().copied().collect())
        };
        outputs.iter().map(read).collect()
    }
}
