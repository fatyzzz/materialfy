//! Runs a wav2vec2 CTC model from an ONNX file, on the CPU and without native libraries.
use std::error::Error;
use std::path::Path;

use rten::{Model, NodeId, Value};
use rten_tensor::prelude::*;
use rten_tensor::NdTensor;

use crate::Emissions;

pub struct AcousticModel {
    model: Model,
    samples: NodeId,
    /// some exports also want a mask; every sample counts here
    mask: Option<NodeId>,
    logits: NodeId,
}

impl AcousticModel {
    pub fn load(path: &Path) -> Result<Self, Box<dyn Error>> {
        let model = Model::load_file(path)?;
        let samples = *model.input_ids().first().ok_or("the model has no input")?;
        let logits = *model.output_ids().first().ok_or("the model has no output")?;
        Ok(Self { samples, mask: model.input_ids().get(1).copied(), logits, model })
    }

    pub fn emissions(&self, samples: &[f32]) -> Result<Emissions, Box<dyn Error>> {
        let shape = [1, samples.len()];
        let mut inputs = vec![(self.samples, NdTensor::from_data(shape, samples.to_vec()).into())];
        if let Some(mask) = self.mask {
            inputs.push((mask, NdTensor::<i32, 2>::full(shape, 1).into()));
        }
        let [logits] = self.model.run_n(inputs, [self.logits], None)?;
        let logits: NdTensor<f32, 3> = Value::try_into(logits)?;
        let letters = logits.size(2);
        Ok(Emissions::from_logits(logits.to_vec(), letters))
    }
}
