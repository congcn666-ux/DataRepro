//! 纯 Rust 确定性合成基准样本生成器（S0 等价对照、S1 1,000 行键冲突）。
//!
//! 本模块仅用于生成和核对合成测试数据，不调用任何业务比较器。

use std::fs;
use std::path::Path;

/// S0 样本固定随机种子。
pub const S0_SEED: u64 = 2026_0001;
/// S1 样本固定随机种子。
pub const S1_SEED: u64 = 2026_1221;
/// S1 数据总行数（不含表头）。
pub const S1_ROW_COUNT: usize = 1_000;
/// S1 中文本货号 `"123"` 所在的 1-based 数据行号（物理第 45 行，表头占物理第 1 行）。
pub const S1_ROW_SKU_123: usize = 44;
/// S1 中文本货号 `"00123"` 所在的 1-based 数据行号（物理第 800 行，表头占物理第 1 行）。
pub const S1_ROW_SKU_00123: usize = 799;

/// 一条商品样本记录（所有金额均以整数“分”精确计算后格式化为两位十进制字符串）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductRow {
    /// 1-based 数据行号（不含表头）。
    pub data_row: usize,
    /// 1-based 物理行号（含第 1 行表头，即 `data_row + 1`）。
    pub physical_row: usize,
    pub sku: String,
    pub product_name: String,
    pub qty: u32,
    pub unit_price_cents: u64,
    pub amount_cents: u64,
    pub updated_at: String,
}

impl ProductRow {
    pub fn unit_price_str(&self) -> String {
        format_cents(self.unit_price_cents)
    }

    pub fn amount_str(&self) -> String {
        format_cents(self.amount_cents)
    }
}

/// 将整数分格式化为严格两位小数的十进制字符串，避免浮点数误差。
pub fn format_cents(cents: u64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

/// 确定性 SplitMix64 伪随机数生成器（无外部依赖，跨平台结果完全一致）。
#[derive(Debug, Clone)]
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_range(&mut self, min: u64, max_inclusive: u64) -> u64 {
        let span = max_inclusive - min + 1;
        min + (self.next_u64() % span)
    }
}

/// 构造 S0 等价对照的左侧 10 条固定记录。
pub fn generate_s0_left_rows() -> Vec<ProductRow> {
    let mut rng = SplitMix64::new(S0_SEED);
    let skus = [
        "SKU-0001", "SKU-0002", "SKU-0003", "SKU-0004", "SKU-0005", "SKU-0006", "SKU-0007",
        "SKU-0008", "SKU-0009", "SKU-0010",
    ];
    skus.iter()
        .enumerate()
        .map(|(idx, sku)| {
            let data_row = idx + 1;
            let qty = rng.next_range(1, 50) as u32;
            let unit_price_cents = rng.next_range(500, 9_999);
            let amount_cents = u64::from(qty) * unit_price_cents;
            ProductRow {
                data_row,
                physical_row: data_row + 1,
                sku: (*sku).to_string(),
                product_name: format!("CatalogItem-{data_row:02}"),
                qty,
                unit_price_cents,
                amount_cents,
                updated_at: format!("2026-12-01T08:{:02}:00Z", idx),
            }
        })
        .collect()
}

/// 构造 S0 等价对照的右侧记录：倒序重排，且仅在忽略字段 `synced_at` 上不同。
pub fn generate_s0_right_rows() -> Vec<ProductRow> {
    let mut rows = generate_s0_left_rows();
    rows.reverse();
    for (idx, row) in rows.iter_mut().enumerate() {
        row.data_row = idx + 1;
        row.physical_row = idx + 2;
        row.updated_at = format!("2026-12-20T19:{:02}:30Z", idx);
    }
    rows
}

/// 构造 S1 1,000 行商品输入表。
///
/// - 当 `reverse_conflict == false`：数据第 44 行为 `"123"`，第 799 行为 `"00123"`。
/// - 当 `reverse_conflict == true`：数据第 44 行为 `"00123"`，第 799 行为 `"123"`。
pub fn generate_s1_input_rows(reverse_conflict: bool) -> Vec<ProductRow> {
    let mut rng = SplitMix64::new(S1_SEED);
    let mut rows = Vec::with_capacity(S1_ROW_COUNT);

    for data_row in 1..=S1_ROW_COUNT {
        let physical_row = data_row + 1;
        let qty_rand = rng.next_range(1, 99) as u32;
        let price_rand = rng.next_range(100, 50_000);
        let ts = format!(
            "2026-12-15T{:02}:{:02}:{:02}Z",
            (data_row / 60) % 24,
            data_row % 60,
            (data_row * 7) % 60
        );

        let row = if data_row == S1_ROW_SKU_123 {
            if !reverse_conflict {
                ProductRow {
                    data_row,
                    physical_row,
                    sku: "123".to_string(),
                    product_name: "Item-123-Plain".to_string(),
                    qty: 10,
                    unit_price_cents: 1_250,
                    amount_cents: 12_500,
                    updated_at: ts,
                }
            } else {
                ProductRow {
                    data_row,
                    physical_row,
                    sku: "00123".to_string(),
                    product_name: "Item-00123-LeadingZero".to_string(),
                    qty: 25,
                    unit_price_cents: 1_980,
                    amount_cents: 49_500,
                    updated_at: ts,
                }
            }
        } else if data_row == S1_ROW_SKU_00123 {
            if !reverse_conflict {
                ProductRow {
                    data_row,
                    physical_row,
                    sku: "00123".to_string(),
                    product_name: "Item-00123-LeadingZero".to_string(),
                    qty: 25,
                    unit_price_cents: 1_980,
                    amount_cents: 49_500,
                    updated_at: ts,
                }
            } else {
                ProductRow {
                    data_row,
                    physical_row,
                    sku: "123".to_string(),
                    product_name: "Item-123-Plain".to_string(),
                    qty: 10,
                    unit_price_cents: 1_250,
                    amount_cents: 12_500,
                    updated_at: ts,
                }
            }
        } else {
            ProductRow {
                data_row,
                physical_row,
                sku: format!("P{data_row:05}"),
                product_name: format!("Product-{data_row:04}"),
                qty: qty_rand,
                unit_price_cents: price_rand,
                amount_cents: u64::from(qty_rand) * price_rand,
                updated_at: ts,
            }
        };

        rows.push(row);
    }

    rows
}

/// 模拟已知正确版本 A 的导入结果：按文本保留全部货号（1,000 条）。
pub fn simulate_known_version_a(input: &[ProductRow]) -> Vec<ProductRow> {
    input.to_vec()
}

/// 模拟已知缺陷版本 B 的导入结果：将纯 ASCII 数字货号错误转成整数（去除前导零），
/// 若键已存在则用后出现行覆盖先出现行。
pub fn simulate_known_version_b(input: &[ProductRow]) -> Vec<ProductRow> {
    let mut out: Vec<ProductRow> = Vec::with_capacity(input.len());
    for row in input {
        let normalized_sku = if !row.sku.is_empty() && row.sku.bytes().all(|b| b.is_ascii_digit()) {
            let trimmed = row.sku.trim_start_matches('0');
            if trimmed.is_empty() {
                "0".to_string()
            } else {
                trimmed.to_string()
            }
        } else {
            row.sku.clone()
        };

        let mut converted = row.clone();
        converted.sku = normalized_sku;

        if let Some(existing) = out.iter_mut().find(|r| r.sku == converted.sku) {
            *existing = converted;
        } else {
            out.push(converted);
        }
    }
    out
}

/// 将商品行渲染为标准 LF 换行 CSV 文本。
pub fn render_csv(header: &str, rows: &[ProductRow]) -> String {
    let mut buf = String::with_capacity(rows.len() * 64 + header.len() + 2);
    buf.push_str(header);
    buf.push('\n');
    for r in rows {
        buf.push_str(&format!(
            "{},{},{},{},{},{}\n",
            r.sku,
            r.product_name,
            r.qty,
            r.unit_price_str(),
            r.amount_str(),
            r.updated_at
        ));
    }
    buf
}

/// 将 S0 与 S1 合成基准 CSV 写入指定目录（通常为 `tests/fixtures/synthetic`）。
pub fn write_synthetic_csv_fixtures(root: &Path) -> Result<(), String> {
    let s0_dir = root.join("s0");
    let s1_dir = root.join("s1");
    fs::create_dir_all(&s0_dir).map_err(|e| format!("创建 S0 目录失败: {e}"))?;
    fs::create_dir_all(&s1_dir).map_err(|e| format!("创建 S1 目录失败: {e}"))?;

    let s0_left = generate_s0_left_rows();
    let s0_right = generate_s0_right_rows();
    fs::write(
        s0_dir.join("s0_left.csv"),
        render_csv(
            "sku,product_name,qty,unit_price,amount,updated_at",
            &s0_left,
        ),
    )
    .map_err(|e| format!("写入 s0_left.csv 失败: {e}"))?;
    fs::write(
        s0_dir.join("s0_right_reordered.csv"),
        render_csv(
            "item_code,title,quantity,price,total_amount,synced_at",
            &s0_right,
        ),
    )
    .map_err(|e| format!("写入 s0_right_reordered.csv 失败: {e}"))?;

    let s1_input = generate_s1_input_rows(false);
    let s1_rev = generate_s1_input_rows(true);
    let s1_a = simulate_known_version_a(&s1_input);
    let s1_b = simulate_known_version_b(&s1_input);
    let s1_rev_a = simulate_known_version_a(&s1_rev);
    let s1_rev_b = simulate_known_version_b(&s1_rev);

    let std_header = "sku,product_name,qty,unit_price,amount,updated_at";
    fs::write(
        s1_dir.join("s1_input.csv"),
        render_csv(std_header, &s1_input),
    )
    .map_err(|e| format!("写入 s1_input.csv 失败: {e}"))?;
    fs::write(
        s1_dir.join("s1_output_a.csv"),
        render_csv(std_header, &s1_a),
    )
    .map_err(|e| format!("写入 s1_output_a.csv 失败: {e}"))?;
    fs::write(
        s1_dir.join("s1_output_b.csv"),
        render_csv(std_header, &s1_b),
    )
    .map_err(|e| format!("写入 s1_output_b.csv 失败: {e}"))?;
    fs::write(
        s1_dir.join("s1_input_reversed_conflict.csv"),
        render_csv(std_header, &s1_rev),
    )
    .map_err(|e| format!("写入 s1_input_reversed_conflict.csv 失败: {e}"))?;
    fs::write(
        s1_dir.join("s1_rev_output_a.csv"),
        render_csv(std_header, &s1_rev_a),
    )
    .map_err(|e| format!("写入 s1_rev_output_a.csv 失败: {e}"))?;
    fs::write(
        s1_dir.join("s1_rev_output_b.csv"),
        render_csv(std_header, &s1_rev_b),
    )
    .map_err(|e| format!("写入 s1_rev_output_b.csv 失败: {e}"))?;

    Ok(())
}
