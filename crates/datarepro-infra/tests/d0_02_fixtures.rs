use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use datarepro_infra::synthetic::{
    generate_s0_left_rows, generate_s0_right_rows, generate_s1_input_rows, render_csv,
    simulate_known_version_a, simulate_known_version_b, S1_ROW_COUNT, S1_ROW_SKU_00123,
    S1_ROW_SKU_123,
};

fn fixtures_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("synthetic")
}

fn parse_simple_csv(content: &str) -> (Vec<String>, Vec<Vec<String>>) {
    let mut lines = content.lines();
    let header: Vec<String> = lines
        .next()
        .expect("csv must have header")
        .split(',')
        .map(str::to_string)
        .collect();
    let rows: Vec<Vec<String>> = lines
        .filter(|line| !line.is_empty())
        .map(|line| line.split(',').map(str::to_string).collect())
        .collect();
    (header, rows)
}

#[test]
fn s0_files_match_generator_and_hand_authored_expectations() {
    let s0_dir = fixtures_root().join("s0");
    let left_raw = fs::read_to_string(s0_dir.join("s0_left.csv")).expect("read s0_left.csv");
    let right_raw = fs::read_to_string(s0_dir.join("s0_right_reordered.csv"))
        .expect("read s0_right_reordered.csv");
    let expected: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(s0_dir.join("s0_expected.json")).expect("read s0_expected.json"),
    )
    .expect("valid s0_expected.json");

    // 确认与纯 Rust 生成器逐字节一致
    assert_eq!(
        left_raw,
        render_csv(
            "sku,product_name,qty,unit_price,amount,updated_at",
            &generate_s0_left_rows()
        )
    );
    assert_eq!(
        right_raw,
        render_csv(
            "item_code,title,quantity,price,total_amount,synced_at",
            &generate_s0_right_rows()
        )
    );

    let (left_hdr, left_rows) = parse_simple_csv(&left_raw);
    let (right_hdr, right_rows) = parse_simple_csv(&right_raw);
    assert_ne!(left_hdr, right_hdr, "S0 左右列名必须不同以测试映射");
    assert_eq!(
        left_rows.len(),
        expected["expected_counts"]["left_total_rows"]
            .as_u64()
            .unwrap() as usize
    );
    assert_eq!(
        right_rows.len(),
        expected["expected_counts"]["right_total_rows"]
            .as_u64()
            .unwrap() as usize
    );

    // 独立验证业务字段在改序与忽略时间戳后完全等价
    let left_map: BTreeMap<String, Vec<String>> = left_rows
        .iter()
        .map(|r| (r[0].clone(), r[1..5].to_vec()))
        .collect();
    let right_map: BTreeMap<String, Vec<String>> = right_rows
        .iter()
        .map(|r| (r[0].clone(), r[1..5].to_vec()))
        .collect();
    assert_eq!(left_map, right_map);

    // 验证行序确实不同，且改序后键集合与手工预期一致
    let left_order: Vec<&str> = left_rows.iter().map(|r| r[0].as_str()).collect();
    let right_order: Vec<&str> = right_rows.iter().map(|r| r[0].as_str()).collect();
    assert_ne!(left_order, right_order);

    let expected_keys: BTreeSet<String> = expected["expected_keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    let actual_keys: BTreeSet<String> = left_map.keys().cloned().collect();
    assert_eq!(actual_keys, expected_keys);

    // 进一步对右侧再做一次轮转重排，验证预期依然不变
    let mut rotated = right_rows.clone();
    rotated.rotate_left(3);
    let rotated_map: BTreeMap<String, Vec<String>> = rotated
        .iter()
        .map(|r| (r[0].clone(), r[1..5].to_vec()))
        .collect();
    assert_eq!(left_map, rotated_map);
}

#[test]
fn s1_files_match_generator_and_hand_authored_expectations() {
    let s1_dir = fixtures_root().join("s1");
    let input_raw = fs::read_to_string(s1_dir.join("s1_input.csv")).expect("read s1_input.csv");
    let a_raw = fs::read_to_string(s1_dir.join("s1_output_a.csv")).expect("read s1_output_a.csv");
    let b_raw = fs::read_to_string(s1_dir.join("s1_output_b.csv")).expect("read s1_output_b.csv");
    let expected: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(s1_dir.join("s1_expected.json")).expect("read s1_expected.json"),
    )
    .expect("valid s1_expected.json");

    let std_header = "sku,product_name,qty,unit_price,amount,updated_at";
    let gen_input = generate_s1_input_rows(false);
    assert_eq!(input_raw, render_csv(std_header, &gen_input));
    assert_eq!(
        a_raw,
        render_csv(std_header, &simulate_known_version_a(&gen_input))
    );
    assert_eq!(
        b_raw,
        render_csv(std_header, &simulate_known_version_b(&gen_input))
    );

    let (_ih, input_rows) = parse_simple_csv(&input_raw);
    let (_ah, a_rows) = parse_simple_csv(&a_raw);
    let (_bh, b_rows) = parse_simple_csv(&b_raw);

    assert_eq!(input_rows.len(), S1_ROW_COUNT);
    assert_eq!(a_rows.len(), 1_000);
    assert_eq!(b_rows.len(), 999);

    // 验收标准：原第 44、799 行分别为文本 123 和 00123
    assert_eq!(input_rows[S1_ROW_SKU_123 - 1][0], "123");
    assert_eq!(input_rows[S1_ROW_SKU_00123 - 1][0], "00123");

    // 独立逐键对照计数（直接用 BTreeMap 核对基准文件，不依赖任何产品比较器）
    let a_map: BTreeMap<String, Vec<String>> = a_rows
        .iter()
        .map(|r| (r[0].clone(), r[1..5].to_vec()))
        .collect();
    let b_map: BTreeMap<String, Vec<String>> = b_rows
        .iter()
        .map(|r| (r[0].clone(), r[1..5].to_vec()))
        .collect();

    assert_eq!(a_map.len(), 1_000);
    assert_eq!(b_map.len(), 999);

    let mut identical = 0usize;
    let mut missing = Vec::new();
    let mut modified = Vec::new();
    for (k, av) in &a_map {
        match b_map.get(k) {
            None => missing.push(k.clone()),
            Some(bv) if bv == av => identical += 1,
            Some(_) => modified.push(k.clone()),
        }
    }
    let added: Vec<String> = b_map
        .keys()
        .filter(|k| !a_map.contains_key(*k))
        .cloned()
        .collect();

    assert_eq!(identical, 998);
    assert_eq!(added.len(), 0);
    assert_eq!(missing, vec!["00123"]);
    assert_eq!(modified, vec!["123"]);

    // 核对手工预期 JSON 字段与实际值一致
    assert_eq!(expected["expected_counts"]["version_a_rows"], 1000);
    assert_eq!(expected["expected_counts"]["version_b_rows"], 999);
    assert_eq!(expected["expected_counts"]["identical_keys"], 998);
    assert_eq!(expected["expected_counts"]["missing_keys"], 1);
    assert_eq!(expected["expected_counts"]["modified_keys"], 1);

    // 核对相反顺序变体
    let rev_raw = fs::read_to_string(s1_dir.join("s1_input_reversed_conflict.csv"))
        .expect("read s1_input_reversed_conflict.csv");
    let rev_a_raw =
        fs::read_to_string(s1_dir.join("s1_rev_output_a.csv")).expect("read s1_rev_output_a.csv");
    let rev_b_raw =
        fs::read_to_string(s1_dir.join("s1_rev_output_b.csv")).expect("read s1_rev_output_b.csv");
    let (_rh, rev_rows) = parse_simple_csv(&rev_raw);
    let (_rah, rev_a_rows) = parse_simple_csv(&rev_a_raw);
    let (_rbh, rev_b_rows) = parse_simple_csv(&rev_b_raw);
    assert_eq!(rev_rows[S1_ROW_SKU_123 - 1][0], "00123");
    assert_eq!(rev_rows[S1_ROW_SKU_00123 - 1][0], "123");
    assert_eq!(rev_a_rows.len(), 1_000);
    assert_eq!(rev_b_rows.len(), 999);
}
