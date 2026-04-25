# PDF Table Extractor

A high-fidelity PDF-to-Excel table extraction tool built in Rust. It uses geometric layout analysis to reconstruct tables from positional XML data.

## 🚀 How it Works

Unlike simple text-based extractors, this tool uses a three-stage geometric pipeline:

1.  **PDF → XML:** Uses Poppler's `pdftohtml -xml` to extract every text block with its exact `(x, y, width, height)` coordinates and font metadata.
2.  **Geometric Analysis:** 
    *   **Scoring Classifier:** Distinguishes between headings, paragraphs, metadata, and table cells.
    *   **Grid Reconstruction:** Clusters blocks into rows and columns based on positional alignment.
    *   **Layout Detection:** Automatically identifies multi-column layouts and cross-page table continuations.
3.  **Excel Generation:** Exports cleaned tables to `.xlsx` workbooks with professional formatting (frozen headers, stripes, auto-fit columns).

## 🛠 Prerequisites

You must have **Poppler** (specifically `pdftohtml`) installed on your system.

### Windows (Chocolatey)
```powershell
choco install poppler
```

### macOS (Homebrew)
```bash
brew install poppler
```

### Linux (Ubuntu/Debian)
```bash
sudo apt install poppler-utils
```

## 📦 Installation

```bash
git clone <repository-url>
cd pdf_table_extractor
cargo build --release
```

## 📖 Usage

```bash
# Basic usage
./target/release/pdf_table_extractor --input samples/report.pdf

# Custom output and noise filtering
./target/release/pdf_table_extractor --input samples/report.pdf --output results/tables.xlsx --min-rows 3 --min-cols 3

# Keep intermediate XML for debugging
./target/release/pdf_table_extractor --input samples/report.pdf --keep-xml --verbose
```

### Options
- `--input <FILE>`: Path to input PDF.
- `--output <FILE>`: Output Excel path (optional).
- `--min-rows <N>`: Filter out "tables" with fewer than N rows (default: 2).
- `--min-cols <N>`: Filter out "tables" with fewer than N columns (default: 2).
- `--keep-xml`: Don't delete the intermediate `.xml` file.
- `--verbose`: Enable debug logging.

## 📂 Project Structure

- `src/`: Core logic and CLI implementation.
  - `xml_extractor.rs`: Geometric grid reconstruction and classification.
  - `excel_writer.rs`: Excel formatting and workbook generation.
- `samples/`: Example PDF and XML files.
- `scripts/`: Helper scripts for debugging.
- `results/`: Default output directory for extracted tables.

## ⚖️ License

Distributed under the MIT License. See `LICENSE` for more information.
