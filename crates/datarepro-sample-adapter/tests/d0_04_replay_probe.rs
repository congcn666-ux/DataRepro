use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use datarepro_core::contract::{
    manifest_is_acceptable_for_compare, parse_and_validate_manifest,
    parse_and_validate_record_line, AdapterRequest, CompletionManifest, NegotiatedVersion,
    ProtocolVersion, RecordLine,
};
use datarepro_infra::hash::sha256_file_prefixed;

fn s1_input_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("synthetic")
        .join("s1")
        .join("s1_input.csv")
}

fn invoke_adapter(
    adapter_bin: &Path,
    variant: &str,
    invocation_id: &str,
    input_path: &Path,
    seed_path: &Path,
    base_dir: &Path,
) -> (CompletionManifest, Vec<RecordLine>, String) {
    let work_dir = base_dir.join("work");
    let output_dir = base_dir.join("out");
    fs::create_dir_all(base_dir).expect("create invocation base_dir");

    let req = AdapterRequest {
        protocol: NegotiatedVersion(ProtocolVersion::v1()),
        invocation_id: invocation_id.to_string(),
        input_path: input_path.to_string_lossy().to_string(),
        work_dir: work_dir.to_string_lossy().to_string(),
        seed_ref: seed_path.to_string_lossy().to_string(),
        output_dir: output_dir.to_string_lossy().to_string(),
        deadline_utc: "2026-12-21T23:59:59Z".to_string(),
        profile_ref: "profile-s1-v1".to_string(),
    };
    let req_path = base_dir.join("request.json");
    fs::write(&req_path, serde_json::to_vec_pretty(&req).unwrap()).expect("write request.json");

    let output = Command::new(adapter_bin)
        .args([
            "--variant",
            variant,
            "--request",
            req_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn datarepro-sample-adapter");

    assert!(
        output.status.success(),
        "adapter failed (variant={variant}, id={invocation_id}): stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let manifest_raw =
        fs::read_to_string(output_dir.join("manifest.json")).expect("read manifest.json");
    let manifest =
        parse_and_validate_manifest(&manifest_raw).expect("manifest must satisfy v1 contract");
    manifest_is_acceptable_for_compare(&manifest).expect("manifest must be acceptable");
    assert_eq!(manifest.invocation_id.as_deref(), Some(invocation_id));

    let records_path = output_dir.join(&manifest.records_file);
    let actual_digest = sha256_file_prefixed(&records_path).expect("hash records.jsonl");
    assert_eq!(manifest.records_digest, actual_digest);

    let records_raw = fs::read_to_string(&records_path).expect("read records.jsonl");
    let records: Vec<RecordLine> = records_raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| parse_and_validate_record_line(line).expect("valid record line"))
        .collect();
    assert_eq!(records.len() as u64, manifest.row_count);

    (manifest, records, records_raw)
}

#[test]
fn controlled_sample_adapter_replays_independently_across_isolated_dirs() {
    let adapter_bin = PathBuf::from(env!("CARGO_BIN_EXE_datarepro-sample-adapter"));
    let root = std::env::temp_dir().join(format!("datarepro_d0_04_probe_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("create temp probe root");

    let seed_path = root.join("shared_readonly_seed.dat");
    fs::write(&seed_path, b"DATAREPRO_SEED_V1_FIXED_20261221").expect("write seed");
    let seed_digest_before = sha256_file_prefixed(&seed_path).unwrap();

    let input_path = s1_input_path();
    let input_digest_before = sha256_file_prefixed(&input_path).unwrap();

    // 版本 A 两次独立重放（不同工作目录与调用 ID）
    let dir_a1 = root.join("run_a_1");
    let dir_a2 = root.join("run_a_2");
    let (m_a1, recs_a1, raw_a1) = invoke_adapter(
        &adapter_bin,
        "a",
        "inv-a-001",
        &input_path,
        &seed_path,
        &dir_a1,
    );
    let (m_a2, recs_a2, raw_a2) = invoke_adapter(
        &adapter_bin,
        "a",
        "inv-a-002",
        &input_path,
        &seed_path,
        &dir_a2,
    );

    assert_eq!(m_a1.build_id, m_a2.build_id);
    assert_eq!(m_a1.row_count, 1_000);
    assert_eq!(m_a2.row_count, 1_000);
    assert_eq!(m_a1.records_digest, m_a2.records_digest);
    assert_eq!(recs_a1, recs_a2);
    assert_eq!(raw_a1, raw_a2);

    // 验证目录互不污染：两个 work_dir 各自保留本次调用自己的 committed_state.json
    let state_a1 = fs::read_to_string(dir_a1.join("work").join("committed_state.json")).unwrap();
    let state_a2 = fs::read_to_string(dir_a2.join("work").join("committed_state.json")).unwrap();
    assert!(state_a1.contains("inv-a-001") && !state_a1.contains("inv-a-002"));
    assert!(state_a2.contains("inv-a-002") && !state_a2.contains("inv-a-001"));

    // 版本 B 两次独立重放
    let dir_b1 = root.join("run_b_1");
    let dir_b2 = root.join("run_b_2");
    let (m_b1, recs_b1, raw_b1) = invoke_adapter(
        &adapter_bin,
        "b",
        "inv-b-001",
        &input_path,
        &seed_path,
        &dir_b1,
    );
    let (m_b2, recs_b2, raw_b2) = invoke_adapter(
        &adapter_bin,
        "b",
        "inv-b-002",
        &input_path,
        &seed_path,
        &dir_b2,
    );

    assert_eq!(m_b1.build_id, m_b2.build_id);
    assert_eq!(m_b1.row_count, 999);
    assert_eq!(m_b2.row_count, 999);
    assert_eq!(m_b1.records_digest, m_b2.records_digest);
    assert_eq!(recs_b1, recs_b2);
    assert_eq!(raw_b1, raw_b2);

    // 确认 A 与 B 产生不同结果，且原始种子与原始输入字节完全未被修改
    assert_ne!(m_a1.records_digest, m_b1.records_digest);
    assert_eq!(
        seed_digest_before,
        sha256_file_prefixed(&seed_path).unwrap()
    );
    assert_eq!(
        input_digest_before,
        sha256_file_prefixed(&input_path).unwrap()
    );

    let _ = fs::remove_dir_all(&root);
}
