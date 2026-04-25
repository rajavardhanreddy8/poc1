//! html_extractor.rs  (v2 — Dual-Mode Extractor)
//!
//! THE PROBLEM WITH v1:
//!   `pdftohtml` does NOT always emit `<table><tr><td>` markup.
//!   For most PDFs it produces absolutely-positioned `<p>` elements:
//!
//!     <p style="position:absolute;top:866px;left:35px">DATE</p>
//!     <p style="position:absolute;top:866px;left:178px">DESCRIPTION</p>
//!     <p style="position:absolute;top:896px;left:35px">01/03/2026</p>
//!     ...
//!
//!   Searching for `<table>` finds nothing → "No tables detected".
//!
//! THE FIX — Two extraction modes:
//!
//!   Mode A — Semantic  : HTML contains `<table><tr><td>` → use CSS selectors (unchanged)
//!   Mode B — Positional: HTML uses position:absolute <p> elements →
//!                        reconstruct table geometry from pixel coordinates
//!
//! Mode B Algorithm:
//!   1. Parse every <p style="position:absolute;top:Tpx;left:Lpx"> → (T, L, text, bold, page)
//!   2. Cluster elements with the same page + similar T (±ROW_TOLERANCE px) → logical rows
//!   3. Identify "header rows" = rows where ≥50% of cells are bold
//!   4. Compute column boundaries from header X-positions (midpoints between adjacent headers)
//!   5. Assign each data cell to a column by X-proximity
//!   6. Detect multi-page table continuation (same headers on page N+1 → extend same table)
//!   7. Apply min_rows / min_cols filters

use log::debug;
use regex::Regex;
use scraper::{ElementRef, Html, Selector};

// ── Tuning constants ──────────────────────────────────────────────────────────

/// Two elements within this many pixels vertically are considered the same row.
const ROW_TOLERANCE: i32 = 22;

/// Minimum fraction of a row's cells that must be bold to classify it as a header.
const HEADER_BOLD_RATIO: f32 = 0.5;

// ── Public types ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ExtractedTable {
    pub name: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct ExtractionConfig {
    pub first_row_as_header: bool,
    pub min_rows: usize,
    pub min_cols: usize,
}

// ── Internal types ────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct Cell {
    page: usize,
    top: i32,
    left: i32,
    text: String,
    is_bold: bool,
}

#[derive(Debug, Clone)]
struct LogicalRow {
    page: usize,
    top: i32,
    cells: Vec<Cell>,
}

#[derive(Debug, Clone)]
struct ColumnDef {
    name: String,
    left_bound: i32,
}

// ── Entry point ───────────────────────────────────────────────────────────────

pub fn extract_tables(html_content: &str, config: &ExtractionConfig) -> Vec<ExtractedTable> {
    let document = Html::parse_document(html_content);
    let table_sel = Selector::parse("table").unwrap();

    if document.select(&table_sel).next().is_some() {
        debug!("Mode A: semantic <table> tags found — using CSS selector extraction");
        extract_semantic_tables(&document, config)
    } else {
        debug!("Mode B: no <table> tags — using coordinate-based reconstruction");
        extract_positioned_tables(html_content, config)
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// Mode A — Semantic <table> extraction
// ══════════════════════════════════════════════════════════════════════════════

fn extract_semantic_tables(document: &Html, config: &ExtractionConfig) -> Vec<ExtractedTable> {
    let table_sel = Selector::parse("table").unwrap();
    let tr_sel    = Selector::parse("tr").unwrap();
    let th_sel    = Selector::parse("th").unwrap();
    let td_sel    = Selector::parse("td").unwrap();
    let thead_sel = Selector::parse("thead tr").unwrap();

    let mut results = Vec::new();

    for (idx, table_el) in document.select(&table_sel).enumerate() {
        let table_num = idx + 1;
        let mut header_cells: Vec<String> = Vec::new();
        let mut data_rows: Vec<Vec<String>> = Vec::new();
        let mut header_found = false;

        // Explicit <thead>
        for tr in table_el.select(&thead_sel) {
            header_cells.extend(collect_mixed_cells(&tr, &th_sel, &td_sel));
        }
        header_found = !header_cells.is_empty();

        let mut first_row = true;
        for tr in table_el.select(&tr_sel) {
            if is_in_thead(&tr) { continue; }
            let has_th = tr.select(&th_sel).next().is_some();
            let cells  = collect_mixed_cells(&tr, &th_sel, &td_sel);
            if cells.is_empty() { continue; }

            if !header_found {
                if (has_th || config.first_row_as_header) && first_row {
                    header_cells = cells;
                    header_found = true;
                    first_row = false;
                    continue;
                }
            }
            first_row = false;
            data_rows.push(cells);
        }

        let width = header_cells.len().max(data_rows.first().map(|r| r.len()).unwrap_or(0));
        if width == 0 { continue; }

        if header_cells.is_empty() {
            header_cells = (1..=width).map(|i| format!("Col{}", i)).collect();
        }

        let mut data_rows: Vec<Vec<String>> = data_rows.into_iter().map(|mut r| {
            r.resize(width, String::new()); r.truncate(width); r
        }).collect();
        header_cells.resize(width, String::new());

        if data_rows.len() < config.min_rows || width < config.min_cols { continue; }

        let used = effective_width(&header_cells, &data_rows);
        header_cells.truncate(used);
        for r in &mut data_rows { r.truncate(used); }

        results.push(ExtractedTable {
            name: format!("Table {}", table_num),
            headers: header_cells,
            rows: data_rows,
        });
    }

    results
}

fn collect_mixed_cells(tr: &ElementRef, th_sel: &Selector, td_sel: &Selector) -> Vec<String> {
    tr.children()
        .filter_map(ElementRef::wrap)
        .filter(|el| matches!(el.value().name(), "th" | "td"))
        .map(|cell| clean_text(cell.text().collect::<String>()))
        .collect()
}

fn is_in_thead(tr: &ElementRef) -> bool {
    let mut node = tr.parent();
    while let Some(parent) = node {
        if let Some(el) = ElementRef::wrap(parent) {
            if el.value().name() == "thead" { return true; }
        }
        node = parent.parent();
    }
    false
}

fn effective_width(headers: &[String], rows: &[Vec<String>]) -> usize {
    for col in (0..headers.len()).rev() {
        let hf = headers.get(col).map(|s| !s.is_empty()).unwrap_or(false);
        let df = rows.iter().any(|r| r.get(col).map(|s| !s.is_empty()).unwrap_or(false));
        if hf || df { return col + 1; }
    }
    headers.len()
}

// ══════════════════════════════════════════════════════════════════════════════
// Mode B — Coordinate-based reconstruction
// ══════════════════════════════════════════════════════════════════════════════

fn extract_positioned_tables(html_content: &str, config: &ExtractionConfig) -> Vec<ExtractedTable> {
    let cells = parse_positioned_cells(html_content);
    debug!("Parsed {} positioned cells across all pages", cells.len());
    if cells.is_empty() { return vec![]; }

    let rows = cluster_into_rows(cells);
    debug!("Clustered into {} logical rows", rows.len());

    build_tables(rows, config)
}

// ── Step 1: Parse positioned <p> elements ────────────────────────────────────

fn parse_positioned_cells(html_content: &str) -> Vec<Cell> {
    let document = Html::parse_document(html_content);
    let div_sel  = Selector::parse("div[id]").unwrap();
    let p_sel    = Selector::parse("p").unwrap();
    let b_sel    = Selector::parse("b").unwrap();

    let top_re  = Regex::new(r"top:(\d+)px").unwrap();
    let left_re = Regex::new(r"left:(\d+)px").unwrap();

    let mut cells: Vec<Cell> = Vec::new();

    for div in document.select(&div_sel) {
        let id = div.value().attr("id").unwrap_or("");
        // Only process page divs (id="page1-div", "page2-div", …)
        if !id.contains("page") { continue; }

        let page_num: usize = id
            .chars()
            .filter(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse()
            .unwrap_or(1);

        for p in div.select(&p_sel) {
            let style = p.value().attr("style").unwrap_or("");
            if !style.contains("position:absolute") { continue; }

            let top = match top_re.captures(style)
                .and_then(|c| c[1].parse::<i32>().ok()) {
                    Some(v) => v, None => continue,
                };
            let left = match left_re.captures(style)
                .and_then(|c| c[1].parse::<i32>().ok()) {
                    Some(v) => v, None => continue,
                };

            let is_bold = p.select(&b_sel).next().is_some();
            let text = clean_text(p.text().collect::<String>());

            if text.is_empty() { continue; }

            cells.push(Cell { page: page_num, top, left, text, is_bold });
        }
    }

    // Sort: page → top → left (ensures deterministic processing order)
    cells.sort_by(|a, b| {
        a.page.cmp(&b.page)
            .then(a.top.cmp(&b.top))
            .then(a.left.cmp(&b.left))
    });
    cells
}

// ── Step 2: Cluster cells into logical rows ───────────────────────────────────
//
// Two cells are in the same row if they are on the same page and their
// top-pixel values differ by at most ROW_TOLERANCE px.

fn cluster_into_rows(cells: Vec<Cell>) -> Vec<LogicalRow> {
    let mut rows: Vec<LogicalRow> = Vec::new();

    for cell in cells {
        // Find the most recent row on the same page within Y-tolerance
        let found = rows.iter_mut().rev().find(|r| {
            r.page == cell.page && (cell.top - r.top).abs() <= ROW_TOLERANCE
        });

        if let Some(row) = found {
            row.top = (row.top + cell.top) / 2; // update representative Y
            row.cells.push(cell);
            row.cells.sort_by_key(|c| c.left);  // keep sorted left→right
        } else {
            rows.push(LogicalRow { page: cell.page, top: cell.top, cells: vec![cell] });
        }
    }

    rows
}

// ── Step 3: Build tables from logical rows ────────────────────────────────────

fn build_tables(rows: Vec<LogicalRow>, config: &ExtractionConfig) -> Vec<ExtractedTable> {
    let mut tables: Vec<ExtractedTable> = Vec::new();
    let mut col_defs: Option<Vec<ColumnDef>> = None;
    let mut current_headers: Vec<String> = Vec::new();
    let mut current_data: Vec<Vec<String>> = Vec::new();
    let mut table_count = 0usize;

    for row in &rows {
        let meaningful: Vec<&Cell> = row.cells.iter()
            .filter(|c| !c.text.trim().is_empty())
            .collect();
        if meaningful.is_empty() { continue; }

        // ── Detect if this row is a header ────────────────────────────────────
        let bold_count  = meaningful.iter().filter(|c| c.is_bold).count();
        let bold_ratio  = bold_count as f32 / meaningful.len() as f32;
        let is_header   = bold_ratio >= HEADER_BOLD_RATIO
                          && meaningful.len() >= config.min_cols;

        if is_header {
            let new_names: Vec<String> = meaningful.iter().map(|c| c.text.clone()).collect();

            // Multi-page continuation: same column names → don't start a new table
            let is_continuation = !current_headers.is_empty()
                && new_names == current_headers;

            if is_continuation {
                debug!("Page {} y={} — continuing previous table (same header)", row.page, row.top);
                // Rebuild col_defs from this page's header positions (may differ slightly)
                col_defs = Some(build_column_defs(&row.cells));
                continue;
            }

            // Flush whatever table was being built
            flush_table(
                &mut tables, &mut table_count,
                &mut current_headers, &mut current_data,
                config,
            );

            // Start new table
            col_defs = Some(build_column_defs(&row.cells));
            current_headers = new_names.clone();
            debug!("New header row (page {}, y={}): {:?}", row.page, row.top, new_names);
            continue;
        }

        // ── Data row ──────────────────────────────────────────────────────────
        if let Some(ref defs) = col_defs {
            let data_row = assign_to_columns(&row.cells, defs);
            // Ignore rows that map to nothing (page headers/footers captured before table starts)
            if data_row.iter().all(|s| s.is_empty()) { continue; }
            debug!("Data row (page {}, y={}): {:?}", row.page, row.top, data_row);
            current_data.push(data_row);
        }
        // No col_defs yet → row is before any header, skip
    }

    // Flush the last table
    flush_table(&mut tables, &mut table_count, &mut current_headers, &mut current_data, config);

    tables
}

fn flush_table(
    tables: &mut Vec<ExtractedTable>,
    count: &mut usize,
    headers: &mut Vec<String>,
    data: &mut Vec<Vec<String>>,
    config: &ExtractionConfig,
) {
    if !headers.is_empty()
        && data.len() >= config.min_rows
        && headers.len() >= config.min_cols
    {
        *count += 1;
        tables.push(ExtractedTable {
            name: format!("Table {}", count),
            headers: headers.clone(),
            rows: data.clone(),
        });
        debug!("Flushed table {} — {} cols × {} rows", count, headers.len(), data.len());
    }
    headers.clear();
    data.clear();
}

// ── Column layout helpers ─────────────────────────────────────────────────────

/// Build column definitions from a header row.
///
/// Column boundaries sit at the midpoint between adjacent header X-positions.
/// The first column's left_bound is 0 (catches anything on the far left).
fn build_column_defs(header_cells: &[Cell]) -> Vec<ColumnDef> {
    let mut sorted: Vec<&Cell> = header_cells.iter()
        .filter(|c| !c.text.is_empty())
        .collect();
    sorted.sort_by_key(|c| c.left);

    sorted.iter().enumerate().map(|(i, cell)| {
        let left_bound = if i == 0 {
            0
        } else {
            (sorted[i - 1].left + cell.left) / 2
        };
        ColumnDef { name: cell.text.clone(), left_bound }
    }).collect()
}

/// Assign each cell in a data row to a column using X-proximity.
///
/// For each cell, the column is the rightmost ColumnDef whose left_bound ≤ cell.left.
/// If multiple cells land in the same column (e.g. multi-line text) they are joined.
fn assign_to_columns(cells: &[Cell], defs: &[ColumnDef]) -> Vec<String> {
    let n = defs.len();
    let mut result: Vec<String> = vec![String::new(); n];

    for cell in cells {
        let col = defs.iter().enumerate().rev()
            .find(|(_, def)| def.left_bound <= cell.left)
            .map(|(i, _)| i)
            .unwrap_or(0);

        if result[col].is_empty() {
            result[col] = cell.text.clone();
        } else {
            result[col].push(' ');
            result[col].push_str(&cell.text);
        }
    }

    result
}

// ── Shared text helper ────────────────────────────────────────────────────────

fn clean_text(raw: String) -> String {
    raw.replace('\u{00a0}', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string()
}