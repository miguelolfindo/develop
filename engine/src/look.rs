//! Looking at photos on Develop server: the picture model (see auto_words.rs) on the processor, in
//! plain Rust, so it runs on any file server.
//!
//! The model's file holds its weights in 8 bits to be small. Small processors are slow at that
//! kind of arithmetic, and it saves nothing here, so the weights are taken out of the 8 bits
//! when the model is opened and it runs in ordinary numbers. That gives what the desktop app
//! finds, 40 times as fast as running the file as it is.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use tract_onnx::pb;
use tract_onnx::prelude::*;

use crate::auto_words::{normalised, picture_input, NUMBERS, SIDE};

/// Memory it takes to open the model and look at photos, in bytes.
pub const MEMORY: u64 = 1_200_000_000;

pub struct Looker {
    model: TypedRunnableModel<TypedModel>,
}

/// The kinds of number in the model's file.
const FLOAT: i32 = 1;
const SIGNED: i32 = 3;

/// The model with ordinary numbers in place of 8-bit ones.
fn in_plain_numbers(g: &mut pb::GraphProto) {
    let whole = |t: &pb::TensorProto| -> Vec<i32> {
        let number = |b: u8| if t.data_type == SIGNED { b as i8 as i32 } else { b as i32 };
        if t.raw_data.is_empty() { t.int32_data.iter().map(|x| number(*x as u8)).collect() } else { t.raw_data.iter().map(|b| number(*b)).collect() }
    };
    let zeros: HashMap<String, Vec<i32>> = g.initializer.iter().filter(|t| t.name.ends_with("_zero_point")).map(|t| (t.name.clone(), whole(t))).collect();
    let mut weights: HashMap<String, Vec<i32>> = HashMap::new();
    let mut scales = Vec::new();
    let mut sums: HashSet<String> = HashSet::new();
    for n in g.node.iter_mut() {
        match n.op_type.as_str() {
            // What goes in stays as it is, at a scale of 1.
            "DynamicQuantizeLinear" => {
                n.op_type = "Identity".into();
                scales.extend(n.output.get(1).cloned());
                n.output.truncate(1);
            }
            "MatMulInteger" | "ConvInteger" => {
                weights.insert(n.input[1].clone(), n.input.get(3).and_then(|z| zeros.get(z)).cloned().unwrap_or_else(|| vec![0]));
                n.input.truncate(2);
                sums.insert(n.output[0].clone());
                n.op_type = if n.op_type == "ConvInteger" { "Conv" } else { "MatMul" }.into();
            }
            "Cast" if sums.contains(&n.input[0]) => {
                n.op_type = "Identity".into();
                n.attribute.clear();
            }
            _ => {}
        }
    }
    for t in g.initializer.iter_mut() {
        // (One zero for all of it, or one for each column.)
        if let Some(zero) = weights.get(&t.name).filter(|z| !z.is_empty()) {
            let plain = whole(t).iter().enumerate().flat_map(|(i, w)| ((w - zero[i % zero.len()]) as f32).to_le_bytes()).collect();
            t.int32_data.clear();
            (t.raw_data, t.data_type) = (plain, FLOAT);
        }
    }
    g.initializer.extend(scales.into_iter().map(|name| pb::TensorProto { name, data_type: FLOAT, raw_data: 1f32.to_le_bytes().to_vec(), ..Default::default() }));
    g.value_info.clear();
}

impl Looker {
    pub fn open(model: &Path) -> Result<Looker, String> {
        let open = || -> TractResult<Looker> {
            let onnx = tract_onnx::onnx();
            let mut file = onnx.proto_model_for_path(model)?;
            if let Some(g) = file.graph.as_mut() {
                in_plain_numbers(g);
            }
            let model = onnx.with_ignore_output_shapes(true).model_for_proto_model(&file)?;
            drop(file);
            let model = model.with_input_fact(0, f32::fact([1, 3, SIDE, SIDE]).into())?.into_optimized()?.into_runnable()?;
            Ok(Looker { model })
        };
        open().map_err(|e| e.to_string())
    }

    /// The picture's numbers (length 1).
    pub fn look(&self, rgb: &image::RgbImage) -> Result<Vec<f32>, String> {
        let look = || -> TractResult<Vec<f32>> {
            let input = Tensor::from_shape(&[1, 3, SIDE, SIDE], &picture_input(rgb))?;
            let out = self.model.run(tvec!(input.into()))?;
            Ok(out[0].as_slice::<f32>()?.to_vec())
        };
        look().map_err(|e| e.to_string()).and_then(|v| if v.len() == NUMBERS && v.iter().all(|x| x.is_finite()) { Ok(normalised(v)) } else { Err("the picture model gave no numbers".into()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sunset_is_found() {
        let model = Path::new(env!("CARGO_MANIFEST_DIR")).join("../models").join(crate::auto_words::MODEL);
        if !model.exists() {
            return;
        }
        // An orange sky, a low sun, and dark hills in front.
        let picture = image::RgbImage::from_fn(480, 320, |x, y| {
            let (dx, dy) = (x as f32 - 240.0, y as f32 - 190.0);
            let far = (dx * dx + dy * dy).sqrt();
            let hill = 235.0 + 12.0 * (x as f32 / 37.0).sin() + 7.0 * (x as f32 / 11.0).sin();
            if y as f32 > hill {
                image::Rgb([14, 9, 16])
            } else if far < 26.0 {
                image::Rgb([255, 244, 190])
            } else {
                let glow = (1.0 - far / 330.0).clamp(0.0, 1.0);
                image::Rgb([(70.0 + 185.0 * glow) as u8, (35.0 + 120.0 * glow * glow) as u8, (70.0 - 30.0 * glow) as u8])
            }
        });
        let numbers = Looker::open(&model).unwrap().look(&picture).unwrap();
        let found = crate::auto_words::find(&numbers, crate::auto_words::built_in());
        assert!(found.iter().any(|a| a.word == "sunset" || a.word == "sunrise"), "{found:?}");
    }
}
