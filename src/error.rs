use thiserror::Error;

#[derive(Error, Debug)]
pub enum ExtractorError {
    #[error("pdftohtml not found. Install poppler-utils:\n  Ubuntu/Debian: sudo apt install poppler-utils\n  macOS:         brew install poppler\n  Windows:       choco install poppler")]
    PdfToHtmlNotFound,

    #[error("pdftohtml failed (exit {code}): {stderr}")]
    PdfToHtmlFailed { code: i32, stderr: String },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Excel write error: {0}")]
    Excel(String),
}
