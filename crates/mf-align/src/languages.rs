//! Which model listens to which language. Spotify names the language of the lyrics itself (`lyrics.language` in the
//! color-lyrics answer), so nothing has to be guessed.
//!
//! One model per language, because the single model that covers all of them (Meta's MMS aligner) is CC-BY-NC, which
//! does not fit a GPL application. All of these are Apache-2.0 fine-tunes of XLSR-53 on Hugging Face.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LanguageModel {
    /// ISO 639-1
    pub language: &'static str,
    /// Hugging Face repository; vocab.json is at its root
    pub repository: &'static str,
    /// the smallest file there that rten can run
    pub file: &'static str,
}

const fn model(language: &'static str, repository: &'static str, file: &'static str) -> LanguageModel {
    LanguageModel { language, repository, file }
}

pub const LANGUAGES: [LanguageModel; 11] = [
    model("en", "Younicorn/wav2vec2-large-xlsr-53-english-ONNX", "onnx/model_fp16.onnx"),
    model("es", "XDcobra/wav2vec2-large-xlsr-53-spanish-ONNX", "onnx/model_int8.onnx"),
    model("pt", "onnx-community/wav2vec2-large-xlsr-53-portuguese-ONNX", "onnx/model_q4.onnx"),
    model("ru", "onnx-community/wav2vec2-large-xlsr-53-russian-ONNX", "onnx/model_int8.onnx"),
    model("de", "XDcobra/wav2vec2-large-xlsr-53-german-ONNX", "onnx/model_int8.onnx"),
    model("fr", "XDcobra/wav2vec2-large-xlsr-53-french-ONNX", "onnx/model_int8.onnx"),
    model("it", "XDcobra/wav2vec2-large-xlsr-53-italian-ONNX", "onnx/model_int8.onnx"),
    model("pl", "XDcobra/wav2vec2-large-xlsr-53-polish-ONNX", "onnx/model_int8.onnx"),
    model("nl", "XDcobra/wav2vec2-large-xlsr-53-dutch-ONNX", "onnx/model_int8.onnx"),
    model("uk", "XDcobra/wav2vec2-large-xlsr-53-ukrainian-ONNX", "onnx/model_int8.onnx"),
    model("ko", "XDcobra/wav2vec2-large-xlsr-53-korean-ONNX", "onnx/model_int8.onnx"),
];

/// The model for a language code such as "pt" or "pt-BR". None: such lyrics keep their estimate.
pub fn for_language(code: &str) -> Option<&'static LanguageModel> {
    let code = code.split(['-', '_']).next()?;
    LANGUAGES.iter().find(|model| model.language.eq_ignore_ascii_case(code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_region_does_not_change_the_model() {
        assert_eq!(for_language("pt-BR").unwrap().language, "pt");
        assert_eq!(for_language("RU").unwrap().language, "ru");
        assert_eq!(for_language("ja"), None);
        assert_eq!(for_language(""), None);
    }
}
