//! OCR：Apple Vision（VNRecognizeTextRequest）识别位图中的文字。
//!
//! 纯原生实现：PNG → CGImage（ImageIO）→ VNImageRequestHandler → 逐行文本。

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::AllocAnyThread;
use objc2_core_foundation::CFData;
use objc2_foundation::{NSArray, NSDictionary, NSString};
use objc2_image_io::CGImageSource;
use objc2_vision::{
    VNImageOption, VNImageRequestHandler, VNRecognizeTextRequest, VNRequest,
    VNRequestTextRecognitionLevel,
};

/// 识别 PNG 位图中的文字，按行返回（默认中英双语，自动检测语言）。
pub fn recognize_text(png: &[u8], languages: &[&str]) -> Result<String, String> {
    let data = CFData::from_bytes(png);
    let source = unsafe { CGImageSource::with_data(&data, None) }
        .ok_or_else(|| "OCR：无法解码图片".to_string())?;
    let image =
        unsafe { source.image_at_index(0, None) }.ok_or_else(|| "OCR：无法解码图片".to_string())?;

    let request = VNRecognizeTextRequest::new();
    request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
    request.setUsesLanguageCorrection(true);
    request.setAutomaticallyDetectsLanguage(true);
    if !languages.is_empty() {
        let language_objects: Vec<Retained<NSString>> = languages
            .iter()
            .map(|language| NSString::from_str(language))
            .collect();
        request.setRecognitionLanguages(&NSArray::from_retained_slice(&language_objects));
    }

    let options = NSDictionary::<VNImageOption, AnyObject>::new();
    let handler = unsafe {
        VNImageRequestHandler::initWithCGImage_options(
            VNImageRequestHandler::alloc(),
            &image,
            &options,
        )
    };
    let image_based: Retained<objc2_vision::VNImageBasedRequest> = request.clone().into_super();
    let requests: Vec<Retained<VNRequest>> = vec![image_based.into_super()];
    handler
        .performRequests_error(&NSArray::from_retained_slice(&requests))
        .map_err(|error| format!("OCR 失败：{error:?}"))?;

    let results = request
        .results()
        .ok_or_else(|| "OCR：没有识别结果".to_string())?;
    let mut lines = Vec::new();
    for observation in results.iter() {
        let candidates = observation.topCandidates(1);
        if let Some(text) = candidates.firstObject() {
            let line = text.string().to_string();
            if !line.trim().is_empty() {
                lines.push(line);
            }
        }
    }
    Ok(lines.join("\n"))
}
