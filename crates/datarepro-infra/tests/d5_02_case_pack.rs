use datarepro_core::case_expect::{
    freeze_case_expectation, s1_required_positives, BaselineConfirmation, CaseBinding,
    CaseExpectationRequest, CaseSampleStatus,
};
use datarepro_core::diff::DiffKind;
use datarepro_core::target::{FrozenTarget, TargetBinding, TargetCondition};
use datarepro_infra::case_pack::{load_case_pack, write_case_pack, WriteCasePackRequest};
use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

fn temp_root(tag: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("d5-02-{tag}-{}-{nonce}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    dir
}

fn formal_draft(sample_digest: &str) -> datarepro_core::case_expect::CaseExpectationDraft {
    freeze_case_expectation(&CaseExpectationRequest {
        sample: CaseSampleStatus {
            independently_rechecked: true,
            stable: true,
            sample_digest: sample_digest.into(),
        },
        binding: CaseBinding {
            sample_digest: sample_digest.into(),
            profile_digest: "sha256:profile".into(),
            seed_digest: "sha256:seed".into(),
            left_build: "sha256:left".into(),
            right_build: "sha256:right".into(),
        },
        positives: s1_required_positives(),
        forbidden: FrozenTarget {
            binding: TargetBinding {
                profile_digest: "sha256:profile".into(),
                seed_digest: "sha256:seed".into(),
            },
            conditions: vec![TargetCondition {
                kind: DiffKind::Missing,
                key_token: "sku=00123".into(),
                field: None,
                left_canonical_value: None,
                right_canonical_value: None,
            }],
        },
        confirmation: BaselineConfirmation {
            confirmed: true,
            note: "S1 基准两条独立货号数量已确认".into(),
        },
        baseline_rule_failures: vec![],
        required_positives: s1_required_positives(),
    })
    .unwrap()
}

fn write_inputs(root: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let sample = root.join("reduced.csv");
    let contract = root.join("contract.json");
    let seed = root.join("seed.dat");
    let origin = root.join("reduced.csv.origin-map.json");
    fs::write(&sample, "sku,qty\n123,10\n00123,25\n").unwrap();
    fs::write(&contract, "{\"protocol\":1}").unwrap();
    fs::write(&seed, b"fixed seed").unwrap();
    fs::write(&origin, "[{\"origin_logical_row\":44}]").unwrap();
    (sample, contract, seed, origin)
}

#[test]
fn pack_moves_to_chinese_path_and_rebinds_aliases() {
    let root = temp_root("move");
    let (sample, contract, seed, origin) = write_inputs(&root);
    let pack = root.join("pack");
    let origin_dir = root.join("local-origin");
    write_case_pack(&WriteCasePackRequest {
        pack_dir: pack.clone(),
        origin_map_dir: origin_dir.clone(),
        origin_map_path: Some(origin),
        case_id: "case-s1".into(),
        draft: formal_draft("sha256:placeholder"),
        sample_path: sample,
        contract_path: contract,
        seed_path: seed,
        left_alias: "sample-a".into(),
        right_alias: "sample-b".into(),
    })
    .unwrap();
    assert!(origin_dir.join("case-s1.origin-map.json").is_file());
    assert!(!pack.join("sample.csv.origin-map.json").exists());
    assert!(!pack.join("case-s1.origin-map.json").exists());

    let moved = root.join("中文案例包");
    fs::rename(&pack, &moved).unwrap();
    let loaded = load_case_pack(&moved, Some("本机甲"), Some("本机乙")).unwrap();
    assert_eq!(loaded.manifest.left_adapter.alias, "本机甲");
    assert_eq!(loaded.manifest.right_adapter.alias, "本机乙");
    assert_eq!(loaded.manifest.positives, s1_required_positives());
    assert!(loaded.sample_path.is_file());
    let manifest_text = fs::read_to_string(moved.join("manifest.json")).unwrap();
    assert!(!manifest_text.contains(":\\"));
    assert!(!manifest_text.contains("password"));
}

#[test]
fn edited_sample_missing_attachment_and_unknown_protocol_refuse_start() {
    let root = temp_root("reject");
    let (sample, contract, seed, origin) = write_inputs(&root);
    let pack = root.join("pack");
    write_case_pack(&WriteCasePackRequest {
        pack_dir: pack.clone(),
        origin_map_dir: root.join("local-origin"),
        origin_map_path: Some(origin),
        case_id: "case-s1".into(),
        draft: formal_draft("sha256:placeholder"),
        sample_path: sample,
        contract_path: contract,
        seed_path: seed,
        left_alias: "sample-a".into(),
        right_alias: "sample-b".into(),
    })
    .unwrap();

    fs::write(pack.join("sample.csv"), "sku,qty\n123,11\n00123,25\n").unwrap();
    let edited = load_case_pack(&pack, None, None).unwrap_err().to_string();
    assert!(edited.contains("摘要不匹配"), "{edited}");

    let root2 = temp_root("missing");
    let (sample, contract, seed, origin) = write_inputs(&root2);
    let pack2 = root2.join("pack");
    write_case_pack(&WriteCasePackRequest {
        pack_dir: pack2.clone(),
        origin_map_dir: root2.join("local-origin"),
        origin_map_path: Some(origin),
        case_id: "case-s1".into(),
        draft: formal_draft("sha256:placeholder"),
        sample_path: sample,
        contract_path: contract,
        seed_path: seed,
        left_alias: "sample-a".into(),
        right_alias: "sample-b".into(),
    })
    .unwrap();
    fs::remove_file(pack2.join("contract.json")).unwrap();
    let missing = load_case_pack(&pack2, None, None).unwrap_err().to_string();
    assert!(missing.contains("附件缺失"), "{missing}");

    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(pack2.join("manifest.json")).unwrap()).unwrap();
    fs::write(pack2.join("contract.json"), "{\"protocol\":1}").unwrap();
    manifest["protocol"] = serde_json::json!(2);
    fs::write(
        pack2.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    let unknown = load_case_pack(&pack2, None, None).unwrap_err().to_string();
    assert!(unknown.contains("未知案例协议主版本"), "{unknown}");
}
