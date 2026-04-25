//! xml_extractor.rs
//!
//! Parses XML produced by `pdftohtml -xml` and reconstructs tables geometrically.
//!
//! Architecture (Scoring Classifier Pipeline):
//!   1. Parse all `<fontspec>` definitions for font metadata.
//!   2. Parse all `<text>` blocks with enriched font info (size, family, bold).
//!   3. Classify each block: Heading / Paragraph / Metadata / TableCell / Noise.
//!   4. Filter: keep only TableCell blocks for grid reconstruction.
//!   5. Cluster into rows → split into regions → score region table_confidence.
//!   6. Build grid → merge continuation rows → detect headers → output.

use log::debug;
use roxmltree::Document;
use std::collections::HashMap;

// ─── Public Types ────────────────────────────────────────────────────────────

/// A single extracted table ready to be written to an Excel sheet.
#[derive(Debug, Clone)]
pub struct ExtractedTable {
    pub name: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub x_clusters: Vec<f32>,
}

/// Extraction configuration knobs exposed through the CLI.
#[derive(Debug, Clone)]
pub struct ExtractionConfig {
    pub first_row_as_header: bool,
    pub min_rows: usize,
    pub min_cols: usize,
}

// ─── Internal Types ──────────────────────────────────────────────────────────

/// Font metadata parsed from `<fontspec>` elements.
#[derive(Debug, Clone)]
struct FontSpec {
    size: f32,
    family: String,
    is_bold_family: bool,
}

/// Classification labels for each text block.
#[derive(Debug, Clone, Copy, PartialEq)]
enum BlockClass {
    Heading,
    Paragraph,
    Metadata,
    TableCell,
    Noise,
}

/// Enriched text block with font metadata and classification.
#[derive(Debug, Clone)]
struct TextBlock {
    text: String,
    top: f32,
    left: f32,
    width: f32,
    height: f32,
    font_size: f32,
    is_bold: bool,
    class: BlockClass,
}

impl TextBlock {
    fn center_y(&self) -> f32 {
        self.top + self.height / 2.0
    }
}

// ─── Phase 1: Parse Font Specs ───────────────────────────────────────────────

fn parse_font_specs(page_node: &roxmltree::Node) -> HashMap<String, FontSpec> {
    let mut fonts = HashMap::new();
    for node in page_node.descendants().filter(|n| n.has_tag_name("fontspec")) {
        let id = node.attribute("id").unwrap_or("").to_string();
        let size = node.attribute("size")
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(12.0);
        let family = node.attribute("family").unwrap_or("").to_string();

        // Fonts with "PS" but NOT "PSMT" in the family name are typically bold variants
        // e.g. "TimesNewRomanPS" = bold, "TimesNewRomanPSMT" = regular
        let fam_upper = family.to_uppercase();
        let is_bold_family = fam_upper.contains("BOLD")
            || (fam_upper.contains("PS") && !fam_upper.contains("PSMT") && !fam_upper.contains("COURIERNEWPS"));

        fonts.insert(id, FontSpec { size, family, is_bold_family });
    }
    fonts
}

// ─── Phase 2: Block-Level Scoring Classifier ─────────────────────────────────

fn classify_blocks(
    blocks: &mut [TextBlock],
    page_width: f32,
    median_font_size: f32,
    row_block_counts: &HashMap<i32, usize>,
) {
    for block in blocks.iter_mut() {
        // Quantize top to match row counting
        let row_key = (block.top / 2.0).round() as i32;
        let blocks_in_row = row_block_counts.get(&row_key).copied().unwrap_or(1);

        let mut scores = [0i32; 5]; // [Heading, Paragraph, Metadata, TableCell, Noise]

        // ── Noise detection (highest priority) ──
        let trimmed = block.text.trim();
        if trimmed.is_empty() {
            scores[4] += 10;
        }
        // Page numbers: "Page X of Y"
        if trimmed.starts_with("Page ") && trimmed.contains(" of ") {
            scores[4] += 10;
        }
        // Bullet markers (standalone bullet characters used as list indicators)
        if trimmed == "•" || trimmed == "o" || trimmed == "·" || trimmed == "-" {
            scores[4] += 5;
        }

        // ── Heading signals ──
        if block.font_size > median_font_size * 1.2 {
            scores[0] += 3;
        }
        // Only a standalone bold block (alone on its line) is a heading
        if block.is_bold && blocks_in_row == 1 {
            scores[0] += 4;
        }
        // Wide bold text alone or with one companion = section title
        if block.is_bold && blocks_in_row == 1 && block.width > page_width * 0.3 {
            scores[0] += 3;
        }

        // ── Paragraph signals ──
        if block.width > page_width * 0.55 {
            scores[1] += 3;
        }
        if trimmed.len() > 70 {
            scores[1] += 2;
        }
        if trimmed.len() > 120 {
            scores[1] += 2;
        }
        if trimmed.ends_with('.') && trimmed.len() > 30 {
            scores[1] += 2;
        }
        // Wide text with few blocks in row AND not bold = paragraph
        if block.width > page_width * 0.4 && blocks_in_row <= 2 && !block.is_bold {
            scores[1] += 2;
        }

        // ── Metadata signals ── (e.g., "Course Code : CS1.301", "L-T-P : 3-1-0")
        if trimmed.contains(':') && blocks_in_row <= 2 && trimmed.len() < 80 {
            scores[2] += 4;
        }
        // Key-value pair where colon is near the middle
        if trimmed.contains(':') && blocks_in_row <= 2 {
            let colon_pos = trimmed.find(':').unwrap_or(0);
            let ratio = colon_pos as f32 / trimmed.len().max(1) as f32;
            if ratio > 0.2 && ratio < 0.8 {
                scores[2] += 2; // colon is in the middle = key:value
            }
        }

        // ── TableCell signals ──
        if block.width < 150.0 {
            scores[3] += 2;
        }
        if blocks_in_row >= 2 && trimmed.len() < 50 {
            scores[3] += 1; // short text in a multi-block row
        }
        if blocks_in_row >= 3 {
            scores[3] += 3;
        }
        if blocks_in_row >= 5 {
            scores[3] += 3; // very strong grid signal
        }
        if blocks_in_row >= 8 {
            scores[3] += 2; // overwhelming grid signal (CO-PO matrices)
        }
        // Short numeric/code content is very table-like
        if trimmed.len() < 20 {
            scores[3] += 1;
        }

        // Find the winning class (ties favor TableCell)
        let classes = [
            BlockClass::Heading,
            BlockClass::Paragraph,
            BlockClass::Metadata,
            BlockClass::TableCell,
            BlockClass::Noise,
        ];

        let mut best_idx = 3; // default to TableCell
        let mut best_score = scores[3];
        for (i, &s) in scores.iter().enumerate() {
            if s > best_score {
                best_score = s;
                best_idx = i;
            }
        }

        block.class = classes[best_idx];
    }
}

/// Compute the median font size across all blocks.
fn median_font_size(blocks: &[TextBlock]) -> f32 {
    if blocks.is_empty() {
        return 12.0;
    }
    let mut sizes: Vec<f32> = blocks.iter().map(|b| b.font_size).collect();
    sizes.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    sizes[sizes.len() / 2]
}

/// Build a map of approximate Y-coordinate → number of blocks at that Y.
/// Uses fine quantization (2px) to avoid mixing blocks from different page regions.
fn build_row_block_counts(blocks: &[TextBlock]) -> HashMap<i32, usize> {
    let mut counts: HashMap<i32, usize> = HashMap::new();
    for block in blocks {
        let key = (block.top / 2.0).round() as i32;
        *counts.entry(key).or_insert(0) += 1;
    }
    counts
}

// ─── Column Layout Detection ─────────────────────────────────────────────────

/// Detect if a page has a two-column layout by looking for a vertical gap
/// in the middle of the page. Returns the x-coordinate of the column boundary.
fn detect_column_boundary(blocks: &[TextBlock], page_width: f32) -> Option<f32> {
    if blocks.len() < 20 {
        return None;
    }

    let midpoint = page_width / 2.0;

    // Collect left-edges of all blocks
    let mut left_edges: Vec<f32> = blocks.iter().map(|b| b.left).collect();
    left_edges.sort_by(|a, b| a.partial_cmp(b).unwrap());

    // Count blocks in each half
    let left_count = left_edges.iter().filter(|&&l| l < midpoint - 30.0).count();
    let right_count = left_edges.iter().filter(|&&l| l > midpoint + 30.0).count();

    // Both halves must have substantial content (at least 15% of total)
    let min_threshold = blocks.len() / 7;
    if left_count < min_threshold || right_count < min_threshold {
        return None;
    }

    // Find the gap: look at block left-edges sorted, find the largest gap
    // in the middle 30%-70% range
    let gap_search_min = page_width * 0.30;
    let gap_search_max = page_width * 0.70;

    let mut best_gap = 0.0f32;
    let mut best_boundary = midpoint;

    for i in 1..left_edges.len() {
        let prev = left_edges[i - 1];
        let curr = left_edges[i];
        let gap = curr - prev;

        // Only consider gaps in the middle zone
        let gap_center = (prev + curr) / 2.0;
        if gap_center > gap_search_min && gap_center < gap_search_max && gap > best_gap {
            best_gap = gap;
            best_boundary = gap_center;
        }
    }

    // The gap must be significant (at least 20px) to indicate a column boundary
    if best_gap >= 20.0 {
        debug!("Column gap detected: {:.0}px gap at x={:.0}", best_gap, best_boundary);
        Some(best_boundary)
    } else {
        None
    }
}

// ─── Main Entry Point ────────────────────────────────────────────────────────

/// Parse `xml_content` and return extracted tables.
pub fn extract_tables(xml_content: &str, config: &ExtractionConfig) -> Vec<ExtractedTable> {
    // roxmltree does not support DTD, so we strip it.
    let clean_xml: String = xml_content
        .lines()
        .filter(|line| !line.trim().starts_with("<!DOCTYPE"))
        .collect::<Vec<_>>()
        .join("\n");

    let doc = match Document::parse(&clean_xml) {
        Ok(d) => d,
        Err(e) => {
            debug!("Failed to parse XML: {}", e);
            return Vec::new();
        }
    };

    let mut results: Vec<ExtractedTable> = Vec::new();

    for page_node in doc.descendants().filter(|n| n.has_tag_name("page")) {
        let page_num = page_node.attribute("number").unwrap_or("1");
        let page_width = page_node.attribute("width")
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(800.0);

        // Phase 1: Parse font specs for this page
        let fonts = parse_font_specs(&page_node);

        // Parse all text blocks with enriched font info
        let mut blocks: Vec<TextBlock> = Vec::new();

        for text_node in page_node.descendants().filter(|n| n.has_tag_name("text")) {
            let top = text_node.attribute("top").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            let left = text_node.attribute("left").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            let width = text_node.attribute("width").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            let height = text_node.attribute("height").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            let font_id = text_node.attribute("font").unwrap_or("").to_string();

            // Resolve font metadata
            let (font_size, is_bold_family) = fonts.get(&font_id)
                .map(|f| (f.size, f.is_bold_family))
                .unwrap_or((12.0, false));

            let has_b_tag = text_node.descendants().any(|n| n.tag_name().name() == "b");
            let is_bold = has_b_tag || is_bold_family;

            let text = text_node.descendants()
                .filter(|n| n.is_text())
                .map(|n| n.text().unwrap_or(""))
                .collect::<Vec<_>>()
                .join("")
                .trim()
                .to_string();

            if !text.is_empty() {
                blocks.push(TextBlock {
                    text, top, left, width, height,
                    font_size, is_bold,
                    class: BlockClass::TableCell, // default, will be classified
                });
            }
        }

        if blocks.is_empty() {
            continue;
        }

        // Pre-merge horizontal words into coherent blocks before classification
        blocks = pre_merge_blocks(blocks);

        // Phase 2: Detect multi-column layout and classify blocks per-column
        let med_size = median_font_size(&blocks);

        // Column detection: build a histogram of block left-edges to find gaps
        let column_boundary = detect_column_boundary(&blocks, page_width);

        if let Some(boundary) = column_boundary {
            debug!("Page {} detected two-column layout at x={:.0}", page_num, boundary);
            // Split blocks into left/right groups and count rows independently
            let (mut left_blocks, mut right_blocks): (Vec<TextBlock>, Vec<TextBlock>) =
                blocks.into_iter().partition(|b| b.left + b.width / 2.0 < boundary);

            // Classify each column independently
            let left_counts = build_row_block_counts(&left_blocks);
            classify_blocks(&mut left_blocks, boundary - 20.0, med_size, &left_counts);
            let right_counts = build_row_block_counts(&right_blocks);
            classify_blocks(&mut right_blocks, page_width - boundary - 20.0, med_size, &right_counts);

            blocks = left_blocks;
            blocks.extend(right_blocks);
        } else {
            let row_counts = build_row_block_counts(&blocks);
            classify_blocks(&mut blocks, page_width, med_size, &row_counts);
        }

        // Filter: keep only TableCell blocks for grid reconstruction
        let table_blocks: Vec<TextBlock> = blocks.into_iter()
            .filter(|b| b.class == BlockClass::TableCell)
            .collect();

        if table_blocks.is_empty() {
            continue;
        }

        let tables = build_table_from_blocks(table_blocks, page_num, config);
        for table in tables {
            let total_rows = table.rows.len() + if !table.headers.is_empty() { 1 } else { 0 };
            if total_rows >= config.min_rows && table.headers.len() >= config.min_cols {
                results.push(table);
            } else {
                debug!("Page {} skipped (below min_rows/min_cols threshold)", page_num);
            }
        }
    }

    merge_tables_across_pages(results)
}

// ─── Cross-Page Table Merging ────────────────────────────────────────────────

fn merge_tables_across_pages(tables: Vec<ExtractedTable>) -> Vec<ExtractedTable> {
    let mut merged: Vec<ExtractedTable> = Vec::new();

    for mut table in tables {
        let mut appended = false;
        if let Some(last) = merged.last_mut() {
            if last.x_clusters.len() == table.x_clusters.len() && !last.x_clusters.is_empty() {
                let mut aligned = true;
                for (x1, x2) in last.x_clusters.iter().zip(table.x_clusters.iter()) {
                    if (x1 - x2).abs() > 30.0 {
                        aligned = false;
                        break;
                    }
                }

                if aligned {
                    if last.headers == table.headers {
                        last.rows.append(&mut table.rows);
                    } else {
                        last.rows.push(table.headers.clone());
                        last.rows.append(&mut table.rows);
                    }
                    appended = true;
                }
            }
        }

        if !appended {
            merged.push(table);
        }
    }

    for (i, t) in merged.iter_mut().enumerate() {
        t.name = format!("Table {}", i + 1);
    }

    merged
}

// ─── Phase 5–6: Geometric Grid Builder ───────────────────────────────────────

fn pre_merge_blocks(mut blocks: Vec<TextBlock>) -> Vec<TextBlock> {
    if blocks.is_empty() {
        return blocks;
    }

    blocks.sort_by(|a, b| a.center_y().partial_cmp(&b.center_y()).unwrap_or(std::cmp::Ordering::Equal));

    let mut merged_blocks = Vec::new();
    let mut current_row = vec![blocks[0].clone()];
    let mut current_avg_y = blocks[0].center_y();

    for block in blocks.into_iter().skip(1) {
        let y_tolerance = block.height.max(10.0) * 0.5;
        if (block.center_y() - current_avg_y).abs() <= y_tolerance {
            current_row.push(block);
            current_avg_y = current_row.iter().map(|b| b.center_y()).sum::<f32>() / current_row.len() as f32;
        } else {
            current_row.sort_by(|a, b| a.left.partial_cmp(&b.left).unwrap_or(std::cmp::Ordering::Equal));
            merged_blocks.extend(merge_horizontal_blocks(current_row));
            current_row = vec![block.clone()];
            current_avg_y = block.center_y();
        }
    }
    current_row.sort_by(|a, b| a.left.partial_cmp(&b.left).unwrap_or(std::cmp::Ordering::Equal));
    merged_blocks.extend(merge_horizontal_blocks(current_row));

    merged_blocks
}

fn build_table_from_blocks(mut blocks: Vec<TextBlock>, page_num: &str, config: &ExtractionConfig) -> Vec<ExtractedTable> {
    let mut extracted_tables = Vec::new();

    // 1. Sort by Y coordinate to cluster into Rows
    blocks.sort_by(|a, b| a.center_y().partial_cmp(&b.center_y()).unwrap_or(std::cmp::Ordering::Equal));

    let mut rows: Vec<Vec<TextBlock>> = Vec::new();
    let mut current_row = vec![blocks[0].clone()];
    let mut current_avg_y = blocks[0].center_y();

    for block in blocks.into_iter().skip(1) {
        let y_tolerance = block.height.max(10.0) * 0.5;
        if (block.center_y() - current_avg_y).abs() < y_tolerance {
            current_row.push(block);
            let sum: f32 = current_row.iter().map(|b| b.center_y()).sum();
            current_avg_y = sum / current_row.len() as f32;
        } else {
            current_row.sort_by(|a, b| a.left.partial_cmp(&b.left).unwrap_or(std::cmp::Ordering::Equal));
            let merged_row = merge_horizontal_blocks(current_row);
            rows.push(merged_row);
            current_row = vec![block.clone()];
            current_avg_y = block.center_y();
        }
    }
    current_row.sort_by(|a, b| a.left.partial_cmp(&b.left).unwrap_or(std::cmp::Ordering::Equal));
    let merged_row = merge_horizontal_blocks(current_row);
    rows.push(merged_row);

    if rows.is_empty() {
        return vec![];
    }

    // 2. Split into contiguous table regions by vertical gaps
    let mut table_regions: Vec<Vec<Vec<TextBlock>>> = Vec::new();
    let mut current_region: Vec<Vec<TextBlock>> = vec![rows[0].clone()];

    for i in 1..rows.len() {
        let curr = &rows[i];
        let prev = &rows[i - 1];

        let prev_y = prev[0].center_y();
        let curr_y = curr[0].center_y();
        let max_h = curr.iter().map(|b| b.height).fold(0.0, f32::max);

        let gap_threshold = max_h.max(12.0) * 2.5;

        if (curr_y - prev_y).abs() > gap_threshold {
            if current_region.len() >= config.min_rows {
                table_regions.push(current_region);
            }
            current_region = vec![curr.clone()];
        } else {
            current_region.push(curr.clone());
        }
    }
    if current_region.len() >= config.min_rows {
        table_regions.push(current_region);
    }

    // Process each region
    for (region_idx, region_rows) in table_regions.into_iter().enumerate() {

        // Phase 3: Region-level table confidence scoring
        let total_blocks: usize = region_rows.iter().map(|r| r.len()).sum();
        if total_blocks == 0 {
            continue;
        }

        // Count rows that have >= 2 blocks (grid-like rows)
        let grid_rows = region_rows.iter().filter(|r| r.len() >= 2).count();
        let table_confidence = grid_rows as f32 / region_rows.len() as f32;

        if table_confidence < 0.4 {
            debug!("Page {} Region {} skipped: table_confidence={:.2}", page_num, region_idx, table_confidence);
            continue;
        }

        // Metadata region detection:
        // If the region is mostly 2-block rows and most text contains colons,
        // it's a key-value metadata block (e.g., "Course Code : CS1.301").
        let max_cols_in_region = region_rows.iter().map(|r| r.len()).max().unwrap_or(0);
        if max_cols_in_region <= 2 {
            let colon_rows = region_rows.iter()
                .filter(|r| r.iter().any(|b| b.text.contains(':')))
                .count();
            let colon_ratio = colon_rows as f32 / region_rows.len() as f32;
            if colon_ratio > 0.4 {
                debug!("Page {} Region {} skipped: metadata region (colon_ratio={:.2})", page_num, region_idx, colon_ratio);
                continue;
            }
        }

        // Find the anchor row (header detection)
        let mut best_row = &region_rows[0];
        let mut max_blocks = 0;
        let mut found_header = false;

        for r in &region_rows {
            let is_paragraph = r.iter().any(|b| b.width > 250.0);
            if is_paragraph {
                continue;
            }

            let bold_count = r.iter().filter(|b| b.is_bold).count();
            let is_header = bold_count > 0 && bold_count >= r.len() / 2;

            if is_header {
                if !found_header || r.len() > max_blocks {
                    best_row = r;
                    max_blocks = r.len();
                    found_header = true;
                }
            } else if !found_header {
                if r.len() > max_blocks {
                    best_row = r;
                    max_blocks = r.len();
                }
            }
        }

        if max_blocks == 0 {
            for r in &region_rows {
                if r.len() > max_blocks {
                    best_row = r;
                    max_blocks = r.len();
                }
            }
        }

        // Generate column clusters from anchor row
        let mut raw_x: Vec<f32> = best_row.iter().map(|b| b.left).collect();
        raw_x.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

        let mut x_clusters = Vec::new();
        for x in raw_x {
            if let Some(last) = x_clusters.last_mut() {
                if x - *last < 20.0 {
                    *last = (*last + x) / 2.0;
                } else {
                    x_clusters.push(x);
                }
            } else {
                x_clusters.push(x);
            }
        }

        let col_count = x_clusters.len();
        if col_count < config.min_cols {
            continue;
        }

        // Map into 2D grid + track header position
        let mut grid: Vec<Vec<String>> = Vec::new();
        let mut header_row_idx = None;

        for r in &region_rows {
            if std::ptr::eq(r, best_row) && found_header {
                header_row_idx = Some(grid.len());
            }

            let mut row_cells = vec![String::new(); col_count];
            for block in r {
                let mut best_col = 0;
                let mut min_dist = f32::MAX;
                for (i, &cx) in x_clusters.iter().enumerate() {
                    let dist = (block.left - cx).abs();
                    if dist < min_dist {
                        min_dist = dist;
                        best_col = i;
                    }
                }
                if row_cells[best_col].is_empty() {
                    row_cells[best_col] = block.text.clone();
                } else {
                    row_cells[best_col] = format!("{} {}", row_cells[best_col], block.text);
                }
            }

            if row_cells.iter().any(|c| !c.trim().is_empty()) {
                grid.push(row_cells);
            }
        }

        if grid.is_empty() {
            continue;
        }

        // Clean up empty columns
        let mut cols_to_keep = vec![false; col_count];
        for row in &grid {
            for (i, cell) in row.iter().enumerate() {
                if !cell.trim().is_empty() {
                    cols_to_keep[i] = true;
                }
            }
        }

        let final_col_count = cols_to_keep.iter().filter(|&&k| k).count();
        if final_col_count < config.min_cols {
            continue;
        }

        // Apply column mask
        let mut cleaned_grid: Vec<Vec<String>> = Vec::new();
        let mut mapped_header_idx = None;

        for (orig_idx, row) in grid.iter().enumerate() {
            if header_row_idx == Some(orig_idx) {
                mapped_header_idx = Some(cleaned_grid.len());
            }
            let final_row: Vec<String> = row.iter().enumerate()
                .filter(|(i, _)| cols_to_keep[*i])
                .map(|(_, cell)| cell.clone())
                .collect();

            let empty_cells = final_row.iter().filter(|c| c.is_empty()).count();
            if empty_cells < final_col_count {
                cleaned_grid.push(final_row);
            }
        }

        if cleaned_grid.is_empty() {
            continue;
        }

        // Phase 4: Merge continuation rows
        // A continuation row is one where most cells are empty and
        // the non-empty cell text should be appended to the row above.
        let mut merged_grid: Vec<Vec<String>> = Vec::new();
        let mut adjusted_header_idx = mapped_header_idx;

        for (idx, row) in cleaned_grid.iter().enumerate() {
            let non_empty_count = row.iter().filter(|c| !c.trim().is_empty()).count();
            let is_continuation = non_empty_count <= 1 && non_empty_count < final_col_count / 2;

            if is_continuation && !merged_grid.is_empty() {
                // Don't merge into the header row itself
                let is_header_row = adjusted_header_idx == Some(merged_grid.len() - 1);
                if !is_header_row {
                    let last = merged_grid.last_mut().unwrap();
                    for (i, cell) in row.iter().enumerate() {
                        if !cell.trim().is_empty() {
                            if last[i].is_empty() {
                                last[i] = cell.clone();
                            } else {
                                last[i] = format!("{} {}", last[i], cell);
                            }
                        }
                    }
                    continue; // consumed into previous row
                }
            }

            // Track header index in the new merged grid
            if mapped_header_idx == Some(idx) {
                adjusted_header_idx = Some(merged_grid.len());
            }
            merged_grid.push(row.clone());
        }

        if merged_grid.is_empty() {
            continue;
        }

        // Extract headers and data rows
        let mut headers;
        let rows;

        if let Some(idx) = adjusted_header_idx {
            headers = merged_grid[idx].clone();
            rows = merged_grid[(idx + 1)..].to_vec();
        } else if config.first_row_as_header && merged_grid.len() > 1 {
            headers = merged_grid[0].clone();
            rows = merged_grid[1..].to_vec();
        } else {
            headers = (1..=final_col_count).map(|i| format!("Column {}", i)).collect();
            rows = merged_grid;
        }

        // Ensure consistency
        let mut rows = rows;
        for row in rows.iter_mut() {
            row.resize(final_col_count, String::new());
        }
        headers.resize(final_col_count, String::new());

        let mut final_x_clusters = Vec::new();
        for (i, &x) in x_clusters.iter().enumerate() {
            if cols_to_keep[i] {
                final_x_clusters.push(x);
            }
        }

        extracted_tables.push(ExtractedTable {
            name: format!("Page {} - Table {}", page_num, region_idx + 1),
            headers,
            rows,
            x_clusters: final_x_clusters,
        });
    }

    extracted_tables
}

/// Merge horizontally adjacent blocks that belong to the same cell.
fn merge_horizontal_blocks(row: Vec<TextBlock>) -> Vec<TextBlock> {
    let mut merged: Vec<TextBlock> = Vec::new();
    for block in row {
        if let Some(last) = merged.last_mut() {
            let gap = block.left - (last.left + last.width);
            // Allow larger gaps for justified text, up to roughly one font height
            let threshold = last.height.max(12.0) * 0.85; 
            if gap <= threshold && gap > -(last.width * 0.5) {
                last.text = format!("{}{}", last.text, if gap > 2.0 { " " } else { "" });
                last.text.push_str(&block.text);
                last.width = (block.left + block.width) - last.left;
                last.top = last.top.min(block.top);
                last.height = last.height.max(block.height);
                last.is_bold = last.is_bold || block.is_bold;
            } else {
                merged.push(block);
            }
        } else {
            merged.push(block);
        }
    }
    merged
}
