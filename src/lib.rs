//! pdf_table_extractor
//!
//! A library for extracting tables from PDF files using geometric layout analysis.
//! The pipeline converts PDF to XML via Poppler's `pdftohtml -xml`, parses the 
//! bounding boxes, and reconstructs the table grid for export to Excel.

pub mod error;
pub mod excel_writer;
pub mod pdf_to_xml;
pub mod xml_extractor;
pub mod html_extractor; // Including this as it was in the src dir, though unused by main
