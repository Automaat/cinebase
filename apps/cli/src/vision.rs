use anyhow::{Result, ensure};
#[cfg(feature = "vision")]
use ort::{session::Session, value::Tensor};
use std::path::Path;

#[cfg(feature = "vision")]
pub(crate) fn environment() -> Result<&'static ort::environment::Environment> {
    static ENV: std::sync::OnceLock<Result<ort::environment::Environment, String>> =
        std::sync::OnceLock::new();
    ENV.get_or_init(|| ort::init().build().map_err(|e| e.to_string()))
        .as_ref()
        .map_err(|e| anyhow::anyhow!("{e}"))
}

pub const MODEL: &str = "siglip2-base-patch16-224-int8";
pub struct Encoder {
    #[cfg(feature = "vision")]
    session: Option<Session>,
    #[cfg(feature = "vision")]
    tokenizer: Option<tokenizers::Tokenizer>,
}

impl Encoder {
    #[cfg(not(feature = "vision"))]
    pub fn new(path: Option<&Path>, _image: bool) -> Result<Self> {
        ensure!(path.is_none(), "rebuild with --features vision for SigLIP");
        Ok(Self {})
    }

    #[cfg(feature = "vision")]
    pub fn new(path: Option<&Path>, image: bool) -> Result<Self> {
        let Some(dir) = path else {
            return Ok(Self {
                session: None,
                tokenizer: None,
            });
        };
        let model = if image { "vision.onnx" } else { "text.onnx" };
        let session = Session::builder(environment()?)?
            .with_intra_threads(4)
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .commit_from_file(dir.join(model))?;
        let tokenizer = if image {
            None
        } else {
            Some(
                tokenizers::Tokenizer::from_file(dir.join("tokenizer.json"))
                    .map_err(anyhow::Error::from_boxed)?,
            )
        };
        Ok(Self {
            session: Some(session),
            tokenizer,
        })
    }

    pub fn image(&mut self, pixels: &[u8]) -> Result<Vec<f32>> {
        ensure!(pixels.len() == 224 * 224 * 3, "invalid RGB input");
        #[cfg(feature = "vision")]
        if let Some(session) = &mut self.session {
            let data: Vec<f32> = (0..3)
                .flat_map(|i| {
                    pixels
                        .iter()
                        .skip(i)
                        .step_by(3)
                        .map(|p| f32::from(*p) / 127.5 - 1.)
                })
                .collect();
            let input = Tensor::from_array(([1, 3, 224, 224], data))?;
            let result = session.run(ort::inputs!["pixel_values"=>input])?;
            let (_, v) = result
                .get("pooler_output")
                .ok_or_else(|| anyhow::anyhow!("missing pooler_output"))?
                .try_extract_tensor::<f32>()?;
            return Ok(v.to_vec());
        }
        // Spatial RGB averages for offline visual similarity without model weights.
        let mut tiles = vec![0.0; 4 * 4 * 3];
        for (i, pixel) in pixels.as_chunks::<3>().0.iter().enumerate() {
            let tile = (i / 224 / 56) * 4 + (i % 224) / 56;
            for k in 0..3 {
                tiles[tile * 3 + k] += f32::from(pixel[k]) + 1.;
            }
        }
        Ok(tiles)
    }

    pub fn text(&mut self, text: &str) -> Result<Option<Vec<f32>>> {
        ensure!(
            !text.trim().is_empty() && text.len() <= 512,
            "invalid query"
        );
        #[cfg(feature = "vision")]
        if let (Some(model), Some(tokenizer)) = (&mut self.session, &self.tokenizer) {
            let encoding = tokenizer
                .encode(text.to_lowercase(), true)
                .map_err(anyhow::Error::from_boxed)?;
            ensure!(
                encoding.len() == 64,
                "expected 64 padded tokens, shorten query"
            );
            let input = Tensor::from_array((
                [1, 64],
                encoding
                    .get_ids()
                    .iter()
                    .map(|n| i64::from(*n))
                    .collect::<Vec<_>>(),
            ))?;
            let result = model.run(ort::inputs!["input_ids"=>input])?;
            let (_, v) = result
                .get("pooler_output")
                .ok_or_else(|| anyhow::anyhow!("missing pooler_output"))?
                .try_extract_tensor::<f32>()?;
            return Ok(Some(v.to_vec()));
        }
        Ok(None)
    }
}

#[cfg(all(test, feature = "vision"))]
#[test]
fn text_and_image_threads_share_ort() {
    let first = environment().unwrap();
    let second = std::thread::spawn(|| environment().unwrap())
        .join()
        .unwrap();
    assert!(std::ptr::eq(first, second));
}
