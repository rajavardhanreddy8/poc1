//! excel_writer.rs
//!
//! Writes extracted tables into an Excel workbook.
//!
//! Sheet layout per table:
//!   Row 1  — Bold, coloured header row (column labels)
//!   Row 2+ — Data rows
//!
//! Each table gets its own worksheet.  Sheet names are truncated to Excel's
//! 31-character limit and made unique by appending a counter if needed.

use crate::xml_extractor::ExtractedTable;
use anyhow::Result;
use log::debug;
use rust_xlsxwriter::{Format, FormatAlign, FormatBorder, Workbook, Worksheet, Color};
use std::path::Path;

/// Write `tables` into an Excel workbook at `out_path`.
pub fn write_workbook(tables: &[ExtractedTable], out_path: &Path) -> Result<()> {
    let mut workbook = Workbook::new();

    if tables.is_empty() {
        // Write a placeholder sheet so the file is valid
        let sheet = workbook.add_worksheet();
        sheet.set_name("No Tables Found")?;
        sheet.write_string(0, 0, "No tables were detected in the PDF.")?;
        workbook.save(out_path)?;
        return Ok(());
    }

    // Track used sheet names to ensure uniqueness
    let mut used_names: std::collections::HashSet<String> = std::collections::HashSet::new();

    for table in tables {
        let sheet_name = unique_sheet_name(&table.name, &mut used_names);
        debug!("Writing sheet: '{}'", sheet_name);

        let sheet = workbook.add_worksheet();
        sheet.set_name(&sheet_name)?;

        write_table(sheet, table)?;
    }

    workbook.save(out_path)
        .map_err(|e| anyhow::anyhow!("Failed to save Excel file: {}", e))?;

    Ok(())
}

/// Render a single `ExtractedTable` onto a `Worksheet`.
fn write_table(sheet: &mut Worksheet, table: &ExtractedTable) -> Result<()> {
    // ── Formats ──────────────────────────────────────────────────────────────

    // Header format: bold, white text on dark blue background, centred, bordered
    let header_fmt = Format::new()
        .set_bold()
        .set_font_color(Color::White)
        .set_background_color(Color::RGB(0x1F_4E_79)) // dark navy
        .set_align(FormatAlign::Center)
        .set_border(FormatBorder::Thin);

    // Alternating row formats for readability
    let row_fmt_light = Format::new()
        .set_border(FormatBorder::Thin)
        .set_background_color(Color::White);

    let row_fmt_alt = Format::new()
        .set_border(FormatBorder::Thin)
        .set_background_color(Color::RGB(0xDD_E8_F0)); // light blue stripe

    // ── Header row (row 0) ────────────────────────────────────────────────────
    for (col_idx, header) in table.headers.iter().enumerate() {
        sheet.write_string_with_format(0, col_idx as u16, header, &header_fmt)?;
    }

    // ── Data rows ─────────────────────────────────────────────────────────────
    for (row_idx, row) in table.rows.iter().enumerate() {
        let excel_row = (row_idx + 1) as u32; // +1 to skip header
        let fmt = if row_idx % 2 == 0 { &row_fmt_light } else { &row_fmt_alt };

        for (col_idx, cell) in row.iter().enumerate() {
            // Try to write as a number if parseable, otherwise as string
            if let Ok(num) = cell.parse::<f64>() {
                sheet.write_number_with_format(excel_row, col_idx as u16, num, fmt)?;
            } else {
                sheet.write_string_with_format(excel_row, col_idx as u16, cell, fmt)?;
            }
        }
    }

    // ── Auto-fit column widths ────────────────────────────────────────────────
    // Estimate widths based on the maximum content length in each column
    let col_count = table.headers.len();
    for col_idx in 0..col_count {
        let header_len = table.headers[col_idx].len();
        let max_data_len = table.rows.iter()
            .map(|r| r.get(col_idx).map(|s| s.len()).unwrap_or(0))
            .max()
            .unwrap_or(0);
        // Excel column width ≈ character count × 1.1 (empirical); cap at 60
        let width = ((header_len.max(max_data_len) as f64) * 1.1).min(60.0).max(8.0);
        sheet.set_column_width(col_idx as u16, width)?;
    }

    // Freeze the header row so it stays visible when scrolling
    sheet.set_freeze_panes(1, 0)?;

    Ok(())
}

// ── Sheet name helpers ────────────────────────────────────────────────────────

/// Excel sheet names: max 31 chars, must be unique.
fn unique_sheet_name(
    preferred: &str,
    used: &mut std::collections::HashSet<String>,
) -> String {
    let base = sanitise_sheet_name(preferred);
    let mut candidate = base.clone();
    let mut counter = 2;
    while used.contains(&candidate) {
        // e.g. "Table 1 (2)"
        let suffix = format!(" ({})", counter);
        let trimmed_base = &base[..base.len().min(31 - suffix.len())];
        candidate = format!("{}{}", trimmed_base, suffix);
        counter += 1;
    }
    used.insert(candidate.clone());
    candidate
}

/// Remove characters Excel disallows in sheet names and truncate to 31 chars.
fn sanitise_sheet_name(name: &str) -> String {
    const FORBIDDEN: &[char] = &[':', '\\', '/', '?', '*', '[', ']'];
    let clean: String = name
        .chars()
        .filter(|c| !FORBIDDEN.contains(c))
        .collect();
    // Truncate to 31
    clean.chars().take(31).collect()
}
