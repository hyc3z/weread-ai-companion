use anyhow::{anyhow, Context, Result};

use super::{join_ocr_tokens, CapturedImage, OcrEngine, OcrLine, OcrWord, Rect};

/// Zero-dependency Windows built-in OCR engine backed by `Windows.Media.Ocr`.
pub struct WinOcrEngine {
    preferred_lang: String,
}

impl WinOcrEngine {
    pub fn new_default() -> Result<Self> {
        #[cfg(windows)]
        {
            // Probe WinRT OCR on a short-lived worker thread so we never call
            // `RoInitialize(RO_INIT_MULTITHREADED)` on Tauri's main STA UI thread
            // (which requires `OleInitialize` / STA for WebView2 and drag-and-drop).
            let lang = std::thread::Builder::new()
                .name("win-ocr-probe".into())
                .spawn(Self::detect_best_language)
                .context("failed to spawn WinRT OCR probe thread")?
                .join()
                .map_err(|_| anyhow!("WinRT OCR probe thread panicked"))??;
            Ok(Self {
                preferred_lang: lang,
            })
        }
        #[cfg(not(windows))]
        {
            Err(anyhow!("Windows.Media.Ocr is only supported on Windows"))
        }
    }

    pub fn language(&self) -> &str {
        &self.preferred_lang
    }

    #[cfg(windows)]
    pub(crate) fn ensure_process_mta() {
        use std::sync::OnceLock;
        use windows::Win32::System::Com::CoIncrementMTAUsage;
        // Keep the process-wide MTA alive for the entire process lifetime without
        // binding the calling thread to MTA (so Tauri's main UI thread stays free
        // to run STA / OleInitialize for WebView2) and without tearing down
        // windows-rs global WinRT FactoryCache entries when worker threads exit.
        static MTA_GUARD: OnceLock<isize> = OnceLock::new();
        MTA_GUARD.get_or_init(|| unsafe {
            CoIncrementMTAUsage()
                .map(|cookie| cookie.0 as isize)
                .unwrap_or(0)
        });
    }

    #[cfg(windows)]
    fn detect_best_language() -> Result<String> {
        use windows::core::HSTRING;
        use windows::Globalization::Language;
        use windows::Media::Ocr::OcrEngine as WinRtOcrEngine;

        Self::ensure_process_mta();

        // 1. Prefer Simplified Chinese for WeRead.
        for candidate in ["zh-Hans-CN", "zh-Hans", "zh-CN", "zh-Hant-TW"] {
            if let Ok(lang) = Language::CreateLanguage(&HSTRING::from(candidate)) {
                if WinRtOcrEngine::IsLanguageSupported(&lang).unwrap_or(false) {
                    return Ok(candidate.to_string());
                }
            }
        }

        // 2. Any installed Chinese OCR pack.
        if let Ok(langs) = WinRtOcrEngine::AvailableRecognizerLanguages() {
            let count = langs.Size().unwrap_or(0);
            for i in 0..count {
                if let Ok(lang) = langs.GetAt(i) {
                    if let Ok(tag) = lang.LanguageTag() {
                        let s = tag.to_string();
                        if s.to_ascii_lowercase().starts_with("zh") {
                            return Ok(s);
                        }
                    }
                }
            }
            if count > 0 {
                if let Ok(first) = langs.GetAt(0) {
                    if let Ok(tag) = first.LanguageTag() {
                        return Ok(tag.to_string());
                    }
                }
            }
        }

        // 3. Fallback to user profile languages.
        if WinRtOcrEngine::TryCreateFromUserProfileLanguages().is_ok() {
            return Ok("user-profile".to_string());
        }

        Err(anyhow!(
            "No Windows.Media.Ocr language pack available. Install Simplified Chinese OCR in Windows Settings."
        ))
    }

    #[cfg(windows)]
    fn create_engine(&self) -> Result<windows::Media::Ocr::OcrEngine> {
        use windows::core::HSTRING;
        use windows::Globalization::Language;
        use windows::Media::Ocr::OcrEngine as WinRtOcrEngine;

        Self::ensure_process_mta();

        if self.preferred_lang != "user-profile" {
            if let Ok(lang) = Language::CreateLanguage(&HSTRING::from(&self.preferred_lang)) {
                if let Ok(engine) = WinRtOcrEngine::TryCreateFromLanguage(&lang) {
                    return Ok(engine);
                }
            }
        }

        WinRtOcrEngine::TryCreateFromUserProfileLanguages()
            .context("Failed to create Windows.Media.Ocr engine from user profile languages")
    }
}

impl OcrEngine for WinOcrEngine {
    fn name(&self) -> &'static str {
        "Windows.Media.Ocr"
    }

    fn recognize(&self, image: &CapturedImage) -> Result<Vec<OcrLine>> {
        #[cfg(not(windows))]
        {
            let _ = image;
            return Err(anyhow!("Windows.Media.Ocr is only supported on Windows"));
        }

        #[cfg(windows)]
        {
            use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
            use windows::Media::Ocr::OcrEngine as WinRtOcrEngine;
            use windows::Storage::Streams::DataWriter;

            anyhow::ensure!(
                image.width > 0 && image.height > 0,
                "cannot run OCR on empty image"
            );

            let engine = self.create_engine()?;
            let max_dim = WinRtOcrEngine::MaxImageDimension().unwrap_or(2600);
            let (scaled, scale_x, scale_y) = image.downscale_if_needed(max_dim);

            let writer = DataWriter::new().context("DataWriter::new failed")?;
            writer
                .WriteBytes(&scaled.bgra)
                .context("DataWriter::WriteBytes failed")?;
            let buffer = writer
                .DetachBuffer()
                .context("DataWriter::DetachBuffer failed")?;

            let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
                &buffer,
                BitmapPixelFormat::Bgra8,
                scaled.width as i32,
                scaled.height as i32,
                BitmapAlphaMode::Premultiplied,
            )
            .context("SoftwareBitmap::CreateCopyWithAlphaFromBuffer failed")?;

            let result = engine
                .RecognizeAsync(&bitmap)
                .context("OcrEngine::RecognizeAsync failed")?
                .get()
                .context("OcrEngine::RecognizeAsync wait failed")?;

            let lines = result.Lines().context("OcrResult::Lines failed")?;
            let line_count = lines.Size()?;
            let mut out = Vec::with_capacity(line_count as usize);

            for i in 0..line_count {
                let line = lines.GetAt(i)?;
                let words = line.Words()?;
                let word_count = words.Size()?;
                if word_count == 0 {
                    continue;
                }

                let mut word_texts = Vec::with_capacity(word_count as usize);
                let mut line_words = Vec::with_capacity(word_count as usize);
                let mut union_rect: Option<Rect> = None;

                for w in 0..word_count {
                    let word = words.GetAt(w)?;
                    let txt = word.Text()?.to_string();
                    let trimmed = txt.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let wr = word.BoundingRect()?;
                    let rect = Rect::from_xywh(
                        wr.X as f64,
                        wr.Y as f64,
                        wr.Width as f64,
                        wr.Height as f64,
                    );
                    if rect.is_valid() {
                        union_rect = Some(match union_rect {
                            Some(acc) => acc.union(&rect),
                            None => rect,
                        });
                        line_words.push(OcrWord {
                            text: trimmed.to_string(),
                            bbox: rect.scale(scale_x, scale_y),
                        });
                    }
                    word_texts.push(trimmed.to_string());
                }

                let Some(bbox) = union_rect else {
                    continue;
                };
                let text = join_ocr_tokens(&word_texts);
                if text.trim().is_empty() {
                    continue;
                }
                line_words.sort_by(|a, b| a.bbox.x1.total_cmp(&b.bbox.x1));

                out.push(OcrLine {
                    text,
                    bbox: bbox.scale(scale_x, scale_y),
                    // Windows.Media.Ocr does not expose per-line confidence scores.
                    score: 0.92,
                    words: line_words,
                });
            }

            Ok(out)
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::paragraph_cluster::{ClusterConfig, ColumnSide, PageIndex};

    /// Render a crisp synthetic dual-column reading page using Win32 GDI
    /// so we can validate `Windows.Media.Ocr` + dual-column clustering end-to-end.
    fn render_dual_column_page(
        font_family: &str,
        left_p1: &str,
        left_p2: &str,
        right_p1: &str,
        right_p2: &str,
    ) -> CapturedImage {
        use std::ffi::c_void;
        use std::mem::size_of;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{COLORREF, RECT};
        use windows::Win32::Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush, DeleteDC,
            DeleteObject, DrawTextW, FillRect, GetDC, ReleaseDC, SelectObject, SetBkMode,
            SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY,
            CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_LEFT,
            DT_WORDBREAK, FF_DONTCARE, FW_NORMAL, OUT_DEFAULT_PRECIS, TRANSPARENT,
        };

        let width = 1280i32;
        let height = 720i32;

        unsafe {
            let screen_dc = GetDC(None);
            let mem_dc = CreateCompatibleDC(screen_dc);

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let mut bits_ptr: *mut c_void = std::ptr::null_mut();
            let hbm = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
                .expect("CreateDIBSection");
            let old_bm = SelectObject(mem_dc, hbm);

            // White paper background
            let white_brush = CreateSolidBrush(COLORREF(0x00FFFFFF));
            let full_rc = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            FillRect(mem_dc, &full_rc, white_brush);
            let _ = DeleteObject(white_brush);

            let mut font_name: Vec<u16> = font_family.encode_utf16().collect();
            font_name.push(0);
            let font = CreateFontW(
                -30,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET.0 as u32,
                OUT_DEFAULT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32,
                CLEARTYPE_QUALITY.0 as u32,
                (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                PCWSTR(font_name.as_ptr()),
            );
            let old_font = SelectObject(mem_dc, font);
            SetBkMode(mem_dc, TRANSPARENT);
            SetTextColor(mem_dc, COLORREF(0x00181818));

            let draw_block = |text: &str, left: i32, top: i32, right: i32, bottom: i32| {
                let mut wide: Vec<u16> = text.encode_utf16().collect();
                let mut rc = RECT {
                    left,
                    top,
                    right,
                    bottom,
                };
                DrawTextW(mem_dc, &mut wide, &mut rc, DT_LEFT | DT_WORDBREAK);
            };

            draw_block(left_p1, 80, 80, 560, 220);
            draw_block(left_p2, 80, 270, 560, 420);
            draw_block(right_p1, 720, 80, 1200, 220);
            draw_block(right_p2, 720, 270, 1200, 420);

            let bytes_len = (width as usize) * (height as usize) * 4;
            let mut bgra = std::slice::from_raw_parts(bits_ptr as *const u8, bytes_len).to_vec();
            for px in bgra.chunks_exact_mut(4) {
                px[3] = 255;
            }

            SelectObject(mem_dc, old_font);
            let _ = DeleteObject(font);
            SelectObject(mem_dc, old_bm);
            let _ = DeleteObject(hbm);
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);

            CapturedImage::new_bgra(width as u32, height as u32, bgra).expect("valid bgra")
        }
    }

    #[test]
    fn real_windows_ocr_and_dual_column_clustering_e2e() {
        let engine = match WinOcrEngine::new_default() {
            Ok(e) => e,
            Err(err) => {
                // Headless Windows Server CI images may have no OCR language packs installed.
                eprintln!("Skipping Windows.Media.Ocr E2E test (no OCR pack installed): {err}");
                return;
            }
        };

        let is_chinese = engine.language().to_ascii_lowercase().starts_with("zh");
        let img = if is_chinese {
            render_dual_column_page(
                "Microsoft YaHei",
                "读书是一场跨越时空的深度对话，能够帮助读者在复杂世界里建立清晰思考框架。",
                "第二段落讨论主动提问的价值，遇到关键概念及时追问可以显著提升理解深度。",
                "右栏内容探讨双栏电子书的排版规律，中间留白沟槽将左右两页自然分隔开来。",
                "结合整页与近页上下文记忆，陪读助手能够准确消解代词并给出贴合语境的解答。",
            )
        } else {
            render_dual_column_page(
                "Segoe UI",
                "Reading deeply is an active dialogue across time that helps readers build clear mental models.",
                "Second paragraph explores why asking questions while reading improves comprehension greatly.",
                "Right column explains dual column book layout where a wide center gutter divides both pages.",
                "Combining full page and recent context memory allows the companion to answer accurately.",
            )
        };

        let raw_lines = engine.recognize(&img).expect("OCR recognize should succeed");
        assert!(
            raw_lines.len() >= 4,
            "expected >= 4 OCR lines from rendered dual-column page (lang={}), got {}: {:?}",
            engine.language(),
            raw_lines.len(),
            raw_lines
        );
        assert!(
            raw_lines.iter().all(|l| !l.words.is_empty()),
            "WinOcrEngine should preserve word-level bounding boxes on every recognized line"
        );

        let cfg = ClusterConfig::default();
        let page = PageIndex::build(&raw_lines, img.width, img.height, &cfg);
        assert!(
            page.is_dual_column,
            "expected dual-column detection on rendered spread; left={:?}, right={:?}",
            page.left_lines,
            page.right_lines
        );

        // Click inside left column first paragraph (y around 115)
        let left_hit = page
            .hit_paragraph(260.0, 115.0, &cfg)
            .expect("should hit left column first paragraph");
        assert_eq!(left_hit.column, ColumnSide::Left);

        // Click inside right column second paragraph (y around 305)
        let right_hit = page
            .hit_paragraph(900.0, 305.0, &cfg)
            .expect("should hit right column second paragraph");
        assert_eq!(right_hit.column, ColumnSide::Right);

        if is_chinese {
            assert!(
                left_hit.paragraph_text.contains("读书") || left_hit.paragraph_text.contains("对话"),
                "unexpected left paragraph: {}",
                left_hit.paragraph_text
            );
            assert!(
                !left_hit.paragraph_text.contains("右栏") && !left_hit.paragraph_text.contains("第二段"),
                "left paragraph leaked neighboring text: {}",
                left_hit.paragraph_text
            );
            assert!(
                right_hit.paragraph_text.contains("上下文")
                    || right_hit.paragraph_text.contains("陪读"),
                "unexpected right paragraph: {}",
                right_hit.paragraph_text
            );
            assert!(
                !right_hit.paragraph_text.contains("读书"),
                "right paragraph leaked left column text: {}",
                right_hit.paragraph_text
            );
        } else {
            let left_lower = left_hit.paragraph_text.to_ascii_lowercase();
            let right_lower = right_hit.paragraph_text.to_ascii_lowercase();
            assert!(
                left_lower.contains("reading") || left_lower.contains("dialogue"),
                "unexpected left paragraph: {}",
                left_hit.paragraph_text
            );
            assert!(
                !left_lower.contains("right column") && !left_lower.contains("second paragraph"),
                "left paragraph leaked neighboring text: {}",
                left_hit.paragraph_text
            );
            assert!(
                right_lower.contains("context") || right_lower.contains("companion"),
                "unexpected right paragraph: {}",
                right_hit.paragraph_text
            );
            assert!(
                !right_lower.contains("reading"),
                "right paragraph leaked left column text: {}",
                right_hit.paragraph_text
            );
        }
    }
}
