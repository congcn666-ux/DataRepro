//! 流式 UTF-8/BOM CSV 解析器（D1-06，覆盖 F02-T01）。
//!
//! 特性：
//! - 支持 UTF-8 与可选 UTF-8 BOM（自动剥离 BOM 且记录 `has_utf8_bom`）；
//! - 基于字节偏移流式统计真实换行（兼容 `\r\n`、`\n`、`\r`），精确给出逻辑记录号（1-based）与物理起止行号；
//! - 严格检查空文件、空表头名、重复表头名、非法 UTF-8 编码位置及每行列宽；
//! - `csv` 默认丢弃真空行，读取时按物理行缺口补回中间空行，尾部空白不计入数据行；
//! - 默认将所有单元格保留为原始文本（`"00123"` 绝不转成数字，空字段默认空文本 `""`，仅显式配置 `null_markers` 才转 `Null`）。

use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::rc::Rc;

use datarepro_core::tabular::{CellRawValue, CsvReadOptions, TabularHeaderInfo, TabularRow};
use thiserror::Error;

/// CSV 流式读取错误（均附带具体行列或字节位置）。
#[derive(Debug, Error)]
pub enum CsvReadError {
    #[error("CSV 文件为空，缺少首行表头")]
    EmptyFile,
    #[error("表头第 {column_index} 列名称为空（物理第 {physical_row} 行）")]
    EmptyHeaderName {
        column_index: usize,
        physical_row: u64,
    },
    #[error("表头存在重复列名 `{name}`（位于第 {column_index} 列，物理第 {physical_row} 行）")]
    DuplicateHeader {
        name: String,
        column_index: usize,
        physical_row: u64,
    },
    #[error("第 {logical_row} 条记录（物理第 {physical_start_row}–{physical_end_row} 行）第 {column_index} 列存在非法 UTF-8 编码（字节偏移 {byte_offset}）")]
    InvalidUtf8 {
        logical_row: u64,
        physical_start_row: u64,
        physical_end_row: u64,
        column_index: usize,
        byte_offset: usize,
    },
    #[error("表头第 {column_index} 列存在非法 UTF-8 编码（字节偏移 {byte_offset}）")]
    InvalidHeaderUtf8 {
        column_index: usize,
        byte_offset: usize,
    },
    #[error("第 {logical_row} 条记录（物理第 {physical_start_row}–{physical_end_row} 行）列数不匹配：表头 {expected} 列，实际 {actual} 列")]
    ColumnCountMismatch {
        logical_row: u64,
        physical_start_row: u64,
        physical_end_row: u64,
        expected: usize,
        actual: usize,
    },
    #[error("CSV 解析语法错误（物理第 {physical_row} 行）: {message}")]
    CsvSyntax { physical_row: u64, message: String },
    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),
}

/// 共享的流式换行索引状态（恒定 O(buffer) 内存）。
#[derive(Debug, Default)]
struct NewlineTracker {
    total_bytes_read: u64,
    prev_was_cr: bool,
    consumed_newlines: u64,
    /// 尚未被记录消费的换行结束字节偏移队列（每个偏移表示该换行完成后的字节位置）。
    pending_newline_ends: VecDeque<u64>,
    /// 已读字节窗口，用于把 csv 记录位置从被跳过的空行推进到真实记录起点。
    log_start: u64,
    log: Vec<u8>,
}

impl NewlineTracker {
    fn feed(&mut self, chunk: &[u8]) {
        self.log.extend_from_slice(chunk);
        for &b in chunk {
            let next_offset = self.total_bytes_read + 1;
            if self.prev_was_cr && b == b'\n' {
                // CRLF 的 \n 归属前一个 \r，不重复计换行
                self.prev_was_cr = false;
            } else if b == b'\r' {
                // 立即记录 \r 结束位置，兼容 csv crate CRLF 预读停在 \n 处的情况
                self.pending_newline_ends.push_back(next_offset);
                self.prev_was_cr = true;
            } else if b == b'\n' {
                self.pending_newline_ends.push_back(next_offset);
                self.prev_was_cr = false;
            } else {
                self.prev_was_cr = false;
            }
            self.total_bytes_read = next_offset;
        }
    }

    fn byte_at(&self, offset: u64) -> Option<u8> {
        if offset < self.log_start {
            return None;
        }
        self.log.get((offset - self.log_start) as usize).copied()
    }

    /// csv 记录位置可能落在被忽略的空行上，推进到下一条真实记录的首字节。
    fn skip_empty_line_prefix(&self, mut offset: u64) -> u64 {
        loop {
            match self.byte_at(offset) {
                Some(b'\n') => offset += 1,
                Some(b'\r') => {
                    offset += 1;
                    if self.byte_at(offset) == Some(b'\n') {
                        offset += 1;
                    }
                }
                _ => return offset,
            }
        }
    }

    fn retain_from(&mut self, offset: u64) {
        if offset <= self.log_start {
            return;
        }
        let drop = (offset - self.log_start) as usize;
        if drop >= self.log.len() {
            self.log.clear();
            self.log_start = offset;
        } else {
            self.log.drain(..drop);
            self.log_start = offset;
        }
    }

    /// 给定单调递增的记录起始字节偏移，返回对应的 1-based 物理起始行号。
    fn physical_line_at_byte(&mut self, byte_offset: u64) -> u64 {
        while let Some(&nl_end) = self.pending_newline_ends.front() {
            if nl_end <= byte_offset {
                self.pending_newline_ends.pop_front();
                self.consumed_newlines += 1;
            } else {
                break;
            }
        }
        1 + self.consumed_newlines
    }
}

struct TrackingReader<R> {
    inner: R,
    tracker: Rc<RefCell<NewlineTracker>>,
}

impl<R: Read> Read for TrackingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.tracker.borrow_mut().feed(&buf[..n]);
        }
        Ok(n)
    }
}

/// 流式 CSV 读取器。
pub struct CsvStreamReader<R: Read> {
    reader: csv::Reader<TrackingReader<R>>,
    tracker: Rc<RefCell<NewlineTracker>>,
    options: CsvReadOptions,
    header: TabularHeaderInfo,
    next_logical_row: u64,
    raw_record: csv::ByteRecord,
    eof: bool,
    /// `csv` 默认丢弃真空行；用物理行缺口把中间空行补回队列。
    pending_rows: VecDeque<TabularRow>,
    last_physical_end_row: u64,
}

impl CsvStreamReader<BufReader<File>> {
    /// 打开本地 CSV 文件，自动检测并剥离 UTF-8 BOM。
    pub fn open_path(path: &Path, options: CsvReadOptions) -> Result<Self, CsvReadError> {
        let mut file = File::open(path)?;
        let mut bom = [0u8; 3];
        let n = file.read(&mut bom)?;
        let has_bom = n == 3 && bom == [0xEF, 0xBB, 0xBF];
        if has_bom {
            file.seek(SeekFrom::Start(3))?;
        } else {
            file.seek(SeekFrom::Start(0))?;
        }
        Self::from_reader(BufReader::new(file), options, has_bom)
    }
}

impl<R: Read> CsvStreamReader<R> {
    /// 从任意已剥离 BOM 的字节流构造流式 CSV 读取器。
    pub fn from_reader(
        reader: R,
        options: CsvReadOptions,
        has_utf8_bom: bool,
    ) -> Result<Self, CsvReadError> {
        let tracker = Rc::new(RefCell::new(NewlineTracker::default()));
        let tracked = TrackingReader {
            inner: reader,
            tracker: Rc::clone(&tracker),
        };

        let mut builder = csv::ReaderBuilder::new();
        builder
            .has_headers(false)
            .flexible(true)
            .delimiter(options.delimiter)
            .quote(options.quote)
            .double_quote(options.double_quote)
            .escape(options.escape);

        let mut csv_reader = builder.from_reader(tracked);
        let mut header_rec = csv::ByteRecord::new();

        let has_first = csv_reader
            .read_byte_record(&mut header_rec)
            .map_err(map_csv_err)?;
        if !has_first || header_rec.is_empty() {
            return Err(CsvReadError::EmptyFile);
        }

        // csv 会跳过前导空行，记录位置仍停在空行起点，需推进到真实表头字节。
        let header_byte = {
            let raw = header_rec
                .position()
                .map(|pos| pos.byte())
                .unwrap_or_else(|| csv_reader.position().byte());
            tracker.borrow().skip_empty_line_prefix(raw)
        };
        let header_start = tracker.borrow_mut().physical_line_at_byte(header_byte);
        tracker.borrow_mut().retain_from(header_byte);

        let mut header_embedded_newlines: u64 = 0;
        let mut columns = Vec::with_capacity(header_rec.len());
        let mut seen = BTreeSet::new();

        for (idx, field_bytes) in header_rec.iter().enumerate() {
            let text =
                std::str::from_utf8(field_bytes).map_err(|e| CsvReadError::InvalidHeaderUtf8 {
                    column_index: idx + 1,
                    byte_offset: e.valid_up_to(),
                })?;
            header_embedded_newlines += count_newlines(text);
            let col_name = text.to_string();
            if col_name.trim().is_empty() {
                return Err(CsvReadError::EmptyHeaderName {
                    column_index: idx + 1,
                    physical_row: header_start,
                });
            }
            if !seen.insert(col_name.clone()) {
                return Err(CsvReadError::DuplicateHeader {
                    name: col_name,
                    column_index: idx + 1,
                    physical_row: header_start,
                });
            }
            columns.push(col_name);
        }

        let header = TabularHeaderInfo {
            sheet_name: None,
            columns,
            has_utf8_bom,
            header_physical_start_row: header_start,
            header_physical_end_row: header_start + header_embedded_newlines,
        };
        let last_physical_end_row = header.header_physical_end_row;

        Ok(Self {
            reader: csv_reader,
            tracker,
            options,
            header,
            next_logical_row: 1,
            raw_record: csv::ByteRecord::new(),
            eof: false,
            pending_rows: VecDeque::new(),
            last_physical_end_row,
        })
    }

    /// 返回表头与 BOM 信息。
    pub fn header(&self) -> &TabularHeaderInfo {
        &self.header
    }

    /// 读取下一条逻辑数据记录；到达文件末尾返回 `Ok(None)`。
    ///
    /// 中间空行会作为 `is_blank_row` 记录返回。文件末尾被解析器跳过的空白不计入数据行。
    pub fn next_row(&mut self) -> Result<Option<TabularRow>, CsvReadError> {
        if let Some(row) = self.pending_rows.pop_front() {
            return Ok(Some(row));
        }
        if self.eof {
            return Ok(None);
        }

        let read = self
            .reader
            .read_byte_record(&mut self.raw_record)
            .map_err(map_csv_err)?;
        if !read {
            self.eof = true;
            return Ok(None);
        }

        let start_byte = {
            let raw = self
                .raw_record
                .position()
                .map(|pos| pos.byte())
                .unwrap_or_else(|| self.reader.position().byte());
            self.tracker.borrow().skip_empty_line_prefix(raw)
        };
        let physical_start_row = self.tracker.borrow_mut().physical_line_at_byte(start_byte);
        self.tracker.borrow_mut().retain_from(start_byte);
        self.enqueue_skipped_blank_rows(physical_start_row);

        let logical_row = self.next_logical_row;
        self.next_logical_row += 1;

        let expected_cols = self.header.columns.len();
        let actual_cols = self.raw_record.len();

        let mut embedded_newlines: u64 = 0;
        let mut decoded = Vec::with_capacity(actual_cols);
        for (idx, field_bytes) in self.raw_record.iter().enumerate() {
            let s = std::str::from_utf8(field_bytes).map_err(|e| CsvReadError::InvalidUtf8 {
                logical_row,
                physical_start_row,
                physical_end_row: physical_start_row + embedded_newlines,
                column_index: idx + 1,
                byte_offset: e.valid_up_to(),
            })?;
            embedded_newlines += count_newlines(s);
            decoded.push(s);
        }
        let physical_end_row = physical_start_row + embedded_newlines;
        self.last_physical_end_row = physical_end_row;

        // 全空行保留（不静默删除）
        let is_single_empty_line = actual_cols == 1 && decoded[0].is_empty() && expected_cols > 1;
        let row = if is_single_empty_line {
            TabularRow {
                logical_row,
                physical_start_row,
                physical_end_row,
                is_blank_row: true,
                cells: vec![CellRawValue::text(""); expected_cols],
            }
        } else {
            if actual_cols != expected_cols {
                return Err(CsvReadError::ColumnCountMismatch {
                    logical_row,
                    physical_start_row,
                    physical_end_row,
                    expected: expected_cols,
                    actual: actual_cols,
                });
            }

            let mut all_empty = true;
            let mut cells = Vec::with_capacity(expected_cols);
            for raw_text in decoded {
                if !raw_text.is_empty() {
                    all_empty = false;
                }
                if self.options.null_markers.iter().any(|m| m == raw_text) {
                    cells.push(CellRawValue::Null);
                } else {
                    cells.push(CellRawValue::text(raw_text));
                }
            }

            TabularRow {
                logical_row,
                physical_start_row,
                physical_end_row,
                is_blank_row: all_empty,
                cells,
            }
        };

        if let Some(blank) = self.pending_rows.pop_front() {
            self.pending_rows.push_back(row);
            Ok(Some(blank))
        } else {
            Ok(Some(row))
        }
    }

    fn enqueue_skipped_blank_rows(&mut self, next_physical_start: u64) {
        let expected_cols = self.header.columns.len();
        let mut physical = self.last_physical_end_row + 1;
        while physical < next_physical_start {
            let logical_row = self.next_logical_row;
            self.next_logical_row += 1;
            self.pending_rows.push_back(TabularRow {
                logical_row,
                physical_start_row: physical,
                physical_end_row: physical,
                is_blank_row: true,
                cells: vec![CellRawValue::text(""); expected_cols],
            });
            physical += 1;
        }
        self.last_physical_end_row = next_physical_start.saturating_sub(1);
    }
}

/// 统计字段内嵌入的换行次数（`\r\n` 计 1 次，单独 `\n` 或 `\r` 各计 1 次）。
fn count_newlines(s: &str) -> u64 {
    let bytes = s.as_bytes();
    let mut count = 0u64;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                count += 1;
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            b'\n' => {
                count += 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    count
}

fn map_csv_err(err: csv::Error) -> CsvReadError {
    let physical_row = err.position().map(|p| p.line()).unwrap_or(0);
    CsvReadError::CsvSyntax {
        physical_row,
        message: err.to_string(),
    }
}
