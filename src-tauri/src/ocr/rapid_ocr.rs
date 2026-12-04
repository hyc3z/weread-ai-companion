use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};

use super::{CapturedImage, OcrEngine, OcrLine};

/// Placeholder adapter for RapidOCR (PP-OCRv4 ONNX Runtime) implementing `OcrEngine`.
///
/// Phase 1 ships with `Windows.Media.Ocr` as the zero-dependency default while keeping
/// the `OcrEngine` trait boundary ready for drop-in ONNX Runtime inference once
/// PP-OCRv4 detection/recognition models (`models/ch_PP-OCRv4_det.onnx`,
/// `models/ch_PP-OCRv4_rec.onnx`, `models/ppocr_keys_v1.txt`) are wired in.
#[derive(Debug, Clone)]
pub struct RapidOcrEngine {
    model_dir: PathBuf,
}

impl RapidOcrEngine {
    pub fn new(model_dir: impl AsRef<Path>) -> Self {
        Self {
            model_dir: model_dir.as_ref().to_path_buf(),
        }
    }

    /// Returns `Some(RapidOcrEngine)` only when ONNX inference support is compiled in
    /// and all required PP-OCRv4 model files exist on disk.
    pub fn try_from_default_models() -> Option<Self> {
        let model_dir = PathBuf::from("models");
        let det = model_dir.join("ch_PP-OCRv4_det.onnx");
        let rec = model_dir.join("ch_PP-OCRv4_rec.onnx");
        let dict = model_dir.join("ppocr_keys_v1.txt");
        if cfg!(feature = "rapid-ocr") && det.exists() && rec.exists() && dict.exists() {
            Some(Self::new(model_dir))
        } else {
            None
        }
    }

    pub fn model_dir(&self) -> &Path {
        &self.model_dir
    }
}

impl OcrEngine for RapidOcrEngine {
    fn name(&self) -> &'static str {
        "RapidOCR (PP-OCRv4 ONNX)"
    }

    fn recognize(&self, _image: &CapturedImage) -> Result<Vec<OcrLine>> {
        Err(anyhow!(
            "RapidOCR ONNX runtime is not enabled in this build (model dir: {}). Falling back to Windows.Media.Ocr.",
            self.model_dir.display()
        ))
    }
}
