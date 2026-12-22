//! 自检探针：稳定入口与漂移入口。
use chrono::{Duration, Utc};
use datarepro_core::contract::{
    parse_and_validate_request, CommitStatus, CompletionManifest, FieldSchema, FieldType,
    InvocationStatus, NegotiatedVersion, ProtocolVersion, RecordLine, SnapshotSourceKind,
    TypedValue,
};
use datarepro_infra::{
    adapter_registry::{AdapterFormat, AdapterRegistry, AdapterSpec},
    adapter_selfcheck::run_self_check,
    hash::sha256_file_prefixed,
    invocation::FrozenInputs,
};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::{self, Command},
};

fn fields() -> Vec<FieldSchema> {
    vec![
        FieldSchema {
            name: "sku".into(),
            field_type: FieldType::Text,
            nullable: false,
        },
        FieldSchema {
            name: "qty".into(),
            field_type: FieldType::Integer,
            nullable: false,
        },
    ]
}

fn probe(path: &Path) {
    let request = parse_and_validate_request(&fs::read_to_string(path).unwrap()).unwrap();
    let input = fs::read_to_string(&request.input_path).unwrap();
    let mut rows = Vec::new();
    for (index, line) in input.lines().skip(1).enumerate() {
        if line.is_empty() {
            continue;
        }
        let mut cols = line.split(',');
        let sku = cols.next().unwrap();
        let mut qty: i64 = cols.next().unwrap().parse().unwrap();
        let drift = env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("drift.flag")))
            .is_some_and(|p| p.exists());
        if drift {
            qty += process::id() as i64;
        }
        rows.push(RecordLine {
            ordinal: (index + 1) as u64,
            fields: BTreeMap::from([
                ("sku".into(), TypedValue::Text(sku.into())),
                ("qty".into(), TypedValue::Integer(qty)),
            ]),
            source_refs: vec![],
        });
    }
    let output = PathBuf::from(&request.output_dir);
    let records = output.join("records.jsonl");
    let body = rows
        .iter()
        .map(|row| serde_json::to_string(row).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(
        &records,
        if body.is_empty() {
            String::new()
        } else {
            format!("{body}\n")
        },
    )
    .unwrap();
    let manifest = CompletionManifest {
        protocol: NegotiatedVersion(ProtocolVersion::v1()),
        source_kind: SnapshotSourceKind::CommittedImport,
        invocation_id: Some(request.invocation_id),
        build_id: Some("v1".into()),
        status: InvocationStatus::Succeeded,
        commit_status: CommitStatus::Committed,
        row_count: rows.len() as u64,
        fields: fields(),
        records_digest: sha256_file_prefixed(&records).unwrap(),
        records_file: "records.jsonl".into(),
        diagnostics: None,
    };
    fs::write(
        output.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
}

fn driver() {
    let root = env::current_dir().unwrap();
    for key in ["LOCALAPPDATA", "XDG_DATA_HOME"] {
        assert_eq!(PathBuf::from(env::var_os(key).unwrap()), root.join("user"));
    }
    fs::create_dir(root.join("work")).unwrap();
    fs::write(root.join("seed"), b"fixed").unwrap();
    let empty = root.join("empty.csv");
    let small = root.join("small.csv");
    fs::write(&empty, "sku,qty\n").unwrap();
    fs::write(&small, "sku,qty\n00123,1\n123,2\n").unwrap();
    let empty_inputs = FrozenInputs::freeze(&empty, &root.join("seed")).unwrap();
    let small_inputs = FrozenInputs::freeze(&small, &root.join("seed")).unwrap();

    let register = |alias: &str| {
        AdapterRegistry::open_user()
            .unwrap()
            .register(
                AdapterSpec {
                    alias: alias.into(),
                    protocol: 1,
                    build_id: "v1".into(),
                    formats: [AdapterFormat::Csv].into(),
                    supports_reset: true,
                    supports_trace: false,
                    allowed_env: Default::default(),
                },
                &env::current_exe().unwrap(),
                &[],
            )
            .unwrap()
            .reference
    };

    let stable = register("stable");
    let report = run_self_check(&root, &empty_inputs, &small_inputs, &stable).unwrap();
    assert!(report.stable && report.reduction_allowed && report.reset_declared);
    assert!(report.diffs.is_empty());
    assert_eq!(report.empty_rounds[0].row_count, 0);
    assert_eq!(report.small_rounds[0].row_count, 2);
    assert_eq!(
        report.small_rounds[0].records_digest,
        report.small_rounds[1].records_digest
    );
    println!(
        "stable empty={}/{} small={}/{} digest={}",
        report.empty_rounds[0].invocation_id,
        report.empty_rounds[1].invocation_id,
        report.small_rounds[0].invocation_id,
        report.small_rounds[1].invocation_id,
        report.small_rounds[0].records_digest
    );

    let drift_dir = root.join("drift");
    fs::create_dir(&drift_dir).unwrap();
    let drift_exe = drift_dir.join("probe.exe");
    fs::copy(env::current_exe().unwrap(), &drift_exe).unwrap();
    fs::write(drift_dir.join("drift.flag"), b"1").unwrap();
    let drift = AdapterRegistry::open_user()
        .unwrap()
        .register(
            AdapterSpec {
                alias: "drift".into(),
                protocol: 1,
                build_id: "v1".into(),
                formats: [AdapterFormat::Csv].into(),
                supports_reset: true,
                supports_trace: false,
                allowed_env: Default::default(),
            },
            &drift_exe,
            &[drift_dir.join("drift.flag")],
        )
        .unwrap()
        .reference;
    let report = run_self_check(&root, &empty_inputs, &small_inputs, &drift).unwrap();
    assert!(!report.stable && !report.reduction_allowed);
    assert!(!report.diffs.is_empty());
    println!(
        "drift small={}/{} diffs={}",
        report.small_rounds[0].invocation_id,
        report.small_rounds[1].invocation_id,
        report.diffs.len()
    );
    let frozen = AdapterRegistry::open_user()
        .unwrap()
        .register(
            AdapterSpec {
                alias: "frozen".into(),
                protocol: 1,
                build_id: "v1".into(),
                formats: [AdapterFormat::Csv].into(),
                supports_reset: false,
                supports_trace: false,
                allowed_env: Default::default(),
            },
            &env::current_exe().unwrap(),
            &[],
        )
        .unwrap()
        .reference;
    let report = run_self_check(&root, &empty_inputs, &small_inputs, &frozen).unwrap();
    assert!(!report.reset_declared && !report.reduction_allowed && !report.stable);
    assert_eq!(report.diffs, ["未声明可重置，禁用约简"]);
    assert!(report.empty_rounds.is_empty() && report.small_rounds.is_empty());
    println!("no_reset reduction_allowed=false");

    restore_inputs(&root, &empty);
    restore_inputs(&root, &small);
}

fn restore_inputs(root: &Path, original: &Path) {
    #[cfg(windows)]
    {
        let perms = original.metadata().unwrap().permissions();
        for dir in fs::read_dir(root.join("work")).unwrap().flatten() {
            let input = dir.path().join("input.csv");
            if input.is_file() {
                fs::set_permissions(&input, perms.clone()).unwrap();
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (root, original);
}

fn main() {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.first().is_some_and(|v| v == "--request") {
        return probe(Path::new(&args[1]));
    }
    if args.first().is_some_and(|v| v == "--driver") {
        return driver();
    }
    let root = env::temp_dir().join(format!("接入自检 {}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let user = root.join("user");
    let status = Command::new(env::current_exe().unwrap())
        .current_dir(&root)
        .arg("--driver")
        .env("LOCALAPPDATA", &user)
        .env("XDG_DATA_HOME", &user)
        .status()
        .unwrap();
    assert!(status.success(), "{status}");
    let _ = Utc::now() + Duration::seconds(1);
    fs::remove_dir_all(root).unwrap();
}
