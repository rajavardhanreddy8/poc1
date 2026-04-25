//! pdf_to_xml.rs
//!
//! Converts a PDF file to XML using the `pdftohtml` CLI tool (part of poppler-utils) with the `-xml` flag.
//!
//! Why XML instead of HTML?
//! ─────────────────────────────────────────────────────
//! `pdftohtml -xml` outputs the exact geometric bounding boxes (`top`, `left`, `width`, `height`) 
//! for every text block in the PDF. This allows us to mathematically reconstruct the table grid
//! rather than relying on explicit `<table>` tags, which Poppler often fails to emit.

use crate::error::ExtractorError;
use anyhow::Result;
use log::debug;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Checks whether `pdftohtml` is available on PATH.
pub fn is_available() -> bool {
    Command::new("pdftohtml")
        .arg("-v")
        .output()
        .map(|o| o.status.success() || !o.stderr.is_empty()) // pdftohtml prints version to stderr
        .unwrap_or(false)
}

/// Convert `pdf_path` → XML file, return path to the generated XML.
///
/// `pdftohtml` flags used:
///   `-xml`          → outputs XML format with bounding boxes
///   `-i`            → ignore images (we only care about text/tables)
///   `-noroundcoord` → keep exact float coordinates for better precision
///
/// Output is written to a temp file next to the input PDF.
pub fn convert(pdf_path: &Path) -> Result<PathBuf> {
    // Check tool availability
    if !is_available() {
        return Err(ExtractorError::PdfToHtmlNotFound.into());
    }

    let stem = pdf_path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();

    let out_dir = pdf_path.parent().unwrap_or(Path::new("."));
    // pdftohtml with -xml creates <stem>.xml
    let xml_path = out_dir.join(format!("{}.xml", stem));

    // Build the output prefix that pdftohtml expects (no extension)
    let out_prefix = out_dir.join(&stem);

    debug!(
        "Running: pdftohtml -xml -i -noroundcoord {} {}",
        pdf_path.display(),
        out_prefix.display()
    );

    let output = Command::new("pdftohtml")
        .args([
            "-xml",
            "-i",
            "-noroundcoord",
            "-enc", "UTF-8",
            pdf_path.to_str().unwrap(),
            out_prefix.to_str().unwrap(),
        ])
        .output()
        .map_err(|_| ExtractorError::PdfToHtmlNotFound)?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        let code = output.status.code().unwrap_or(-1);
        return Err(ExtractorError::PdfToHtmlFailed { code, stderr }.into());
    }

    if !xml_path.exists() {
        anyhow::bail!(
            "pdftohtml ran but expected output '{}' not found",
            xml_path.display()
        );
    }

    Ok(xml_path)
}
