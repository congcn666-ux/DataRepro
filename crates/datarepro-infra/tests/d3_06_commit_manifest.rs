//! 合成完成清单验收。独立驱动隔离本机登记目录。
use chrono::{Duration, Utc};
use datarepro_core::contract::{
    CommitStatus, CompletionManifest, FieldSchema, FieldType, InvocationStatus, NegotiatedVersion,
    ProtocolVersion, RecordLine, SnapshotSourceKind, TypedValue,
};
use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_core::rules::{compile_contract, CompareContract, FieldRuleSpec, TextNormalization};
use datarepro_infra::{
    adapter_process::{ProcessResult, StreamLog},
    adapter_registry::{AdapterFormat, AdapterRef, AdapterRegistry, AdapterSpec},
    artifact_publish::{list_indexed_artifacts, run_snapshot_db_path},
    commit_accept::{accept_invocation_commit, publish_accepted_commit, CommitAcceptError},
    hash::sha256_file_prefixed,
    invocation::{FrozenInputs, InvocationWorkspace},
    project_store::ProjectStore,
    snapshot_store::{SnapshotSide, SnapshotState, SnapshotStore},
};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration as Span, SystemTime},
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

fn record(ordinal: u64, sku: &str, qty: i64) -> String {
    serde_json::to_string(&RecordLine {
        ordinal,
        fields: BTreeMap::from([
            ("sku".into(), TypedValue::Text(sku.into())),
            ("qty".into(), TypedValue::Integer(qty)),
        ]),
        source_refs: vec![],
    })
    .unwrap()
}

fn success(id: &str) -> ProcessResult {
    ProcessResult {
        invocation_id: id.into(),
        pid: Some(1),
        exit_code: Some(0),
        elapsed_ms: 1,
        forced: false,
        quarantined: false,
        stdout: StreamLog::default(),
        stderr: StreamLog::default(),
        failure: None,
    }
}

fn write_commit(
    workspace: &InvocationWorkspace,
    invocation_id: &str,
    commit: CommitStatus,
    declared: u64,
    lines: &[String],
) {
    let output = PathBuf::from(&workspace.request().output_dir);
    let records = output.join("records.jsonl");
    let body = if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", lines.join("\n"))
    };
    fs::write(&records, body).unwrap();
    let manifest = CompletionManifest {
        protocol: NegotiatedVersion(ProtocolVersion::v1()),
        source_kind: SnapshotSourceKind::CommittedImport,
        invocation_id: Some(invocation_id.into()),
        build_id: Some("v1".into()),
        status: InvocationStatus::Succeeded,
        commit_status: commit,
        row_count: declared,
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

fn rejected(err: CommitAcceptError, needle: &str) {
    let text = err.to_string();
    assert!(text.contains(needle), "{text}");
}

fn driver() {
    let root = env::current_dir().unwrap();
    for key in ["LOCALAPPDATA", "XDG_DATA_HOME"] {
        assert_eq!(PathBuf::from(env::var_os(key).unwrap()), root.join("user"));
    }
    let pin = AdapterRegistry::open_user()
        .unwrap()
        .register(
            AdapterSpec {
                alias: "probe".into(),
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
        .reference;
    let csv = root.join("表.csv");
    fs::write(&csv, "sku,qty\n00123,1\n").unwrap();
    fs::write(root.join("seed"), b"fixed").unwrap();
    fs::create_dir(root.join("work")).unwrap();
    let inputs = FrozenInputs::freeze(&csv, &root.join("seed")).unwrap();

    let ok = inputs
        .prepare(&root, "ok", Utc::now() + Duration::seconds(30))
        .unwrap();
    write_commit(
        &ok,
        &ok.request().invocation_id,
        CommitStatus::Committed,
        2,
        &[record(1, "00123", 1), record(2, "123", 2)],
    );
    let accepted =
        accept_invocation_commit(&ok, &success(&ok.request().invocation_id), &pin).unwrap();
    assert_eq!(accepted.manifest.row_count, 2);
    println!("accepted {} rows=2", ok.request().invocation_id);
    restore(&ok, &csv);

    let empty = inputs
        .prepare(&root, "empty", Utc::now() + Duration::seconds(30))
        .unwrap();
    write_commit(
        &empty,
        &empty.request().invocation_id,
        CommitStatus::Committed,
        0,
        &[],
    );
    let accepted =
        accept_invocation_commit(&empty, &success(&empty.request().invocation_id), &pin).unwrap();
    assert_eq!(accepted.manifest.row_count, 0);
    println!("zero_row {} rows=0", empty.request().invocation_id);
    restore(&empty, &csv);

    reject_case(
        &inputs,
        &root,
        &pin,
        &csv,
        "not_committed",
        "未确认提交",
        |w| {
            write_commit(
                w,
                &w.request().invocation_id,
                CommitStatus::NotCommitted,
                1,
                &[record(1, "00123", 1)],
            );
        },
    );
    reject_case(
        &inputs,
        &root,
        &pin,
        &csv,
        "short",
        "声明 100 条但只收到 99 条",
        |w| {
            let lines: Vec<_> = (1..=99).map(|i| record(i, "00123", 1)).collect();
            write_commit(
                w,
                &w.request().invocation_id,
                CommitStatus::Committed,
                100,
                &lines,
            );
        },
    );
    reject_case(
        &inputs,
        &root,
        &pin,
        &csv,
        "wrong_id",
        "调用 ID 与本次请求不一致",
        |w| {
            write_commit(
                w,
                "inv_other",
                CommitStatus::Committed,
                1,
                &[record(1, "00123", 1)],
            );
        },
    );
    reject_case(
        &inputs,
        &root,
        &pin,
        &csv,
        "expired",
        "已过期或未在记录文件之后最后发布",
        |w| {
            write_commit(
                w,
                &w.request().invocation_id,
                CommitStatus::Committed,
                1,
                &[record(1, "00123", 1)],
            );
            let records = PathBuf::from(&w.request().output_dir).join("records.jsonl");
            let file = fs::File::options().write(true).open(&records).unwrap();
            file.set_modified(SystemTime::now() + Span::from_secs(2))
                .unwrap();
        },
    );
    reject_case(
        &inputs,
        &root,
        &pin,
        &csv,
        "exit0_no_manifest",
        "缺少完成清单",
        |_| {},
    );

    let compiled = compile_contract(&CompareContract {
        protocol: 1,
        input_mapping: BTreeMap::from([("sku".into(), "sku".into()), ("qty".into(), "qty".into())]),
        left_mapping: BTreeMap::from([("sku".into(), "sku".into()), ("qty".into(), "qty".into())]),
        right_mapping: BTreeMap::from([("sku".into(), "sku".into()), ("qty".into(), "qty".into())]),
        fields: vec![
            FieldRuleSpec {
                canonical_name: "sku".into(),
                field_type: FieldType::Text,
                text_norm: TextNormalization::default(),
                decimal: None,
                date_format: None,
                null_markers: vec![],
            },
            FieldRuleSpec {
                canonical_name: "qty".into(),
                field_type: FieldType::Integer,
                text_norm: TextNormalization::default(),
                decimal: None,
                date_format: None,
                null_markers: vec![],
            },
        ],
        business_keys: vec!["sku".into()],
        ignored_fields: vec![],
        allowed_changes: vec![],
        assertions: vec![],
        protected_target_fields: vec![],
    })
    .unwrap();
    let proj = root.join("proj");
    let (project, _) = ProjectStore::create(
        &proj,
        "提交发布",
        ProjectMode::DualImport,
        RetentionPolicy::WorkSession,
    )
    .unwrap();
    let accepted =
        accept_invocation_commit(&ok, &success(&ok.request().invocation_id), &pin).unwrap();
    let run_id = "run-d3-06";
    let db = run_snapshot_db_path(&proj, run_id);
    let mut store = SnapshotStore::open(&db).unwrap();
    assert!(store.list_snapshots().unwrap().is_empty());
    let interrupted = store
        .ingest_accepted_commit(SnapshotSide::Left, &accepted, &compiled, Some(1))
        .unwrap_err();
    assert!(interrupted.to_string().contains("注入写入中断"));
    drop(store);
    let store = SnapshotStore::open(&db).unwrap();
    assert!(store.list_snapshots().unwrap().is_empty());
    println!("interrupt {} snapshots=0", ok.request().invocation_id);
    drop(store);

    let mut store = SnapshotStore::open(&db).unwrap();
    let published = publish_accepted_commit(
        &project,
        &mut store,
        run_id,
        SnapshotSide::Left,
        &accepted,
        &compiled,
    )
    .unwrap();
    assert_eq!(published.row_count, 2);
    assert_eq!(published.source_kind, SnapshotSourceKind::CommittedImport);
    assert_eq!(published.commit_status, CommitStatus::Committed);
    drop(store);
    let store = SnapshotStore::open(&db).unwrap();
    let summary = store
        .get_snapshot_summary(&published.snapshot_id)
        .unwrap()
        .unwrap();
    assert_eq!(summary.state, SnapshotState::Published);
    assert_eq!(store.count_records(&published.snapshot_id).unwrap(), 2);
    assert_eq!(list_indexed_artifacts(&project, run_id).unwrap().len(), 1);
    println!(
        "published {} snapshot={} rows=2 indexed=1",
        ok.request().invocation_id,
        published.snapshot_id
    );

    let empty_accepted =
        accept_invocation_commit(&empty, &success(&empty.request().invocation_id), &pin).unwrap();
    let empty_run = "run-d3-06-empty";
    let mut empty_store = SnapshotStore::open(run_snapshot_db_path(&proj, empty_run)).unwrap();
    let empty_published = publish_accepted_commit(
        &project,
        &mut empty_store,
        empty_run,
        SnapshotSide::Left,
        &empty_accepted,
        &compiled,
    )
    .unwrap();
    assert_eq!(empty_published.row_count, 0);
    drop(empty_store);
    let empty_store = SnapshotStore::open(run_snapshot_db_path(&proj, empty_run)).unwrap();
    assert_eq!(
        empty_store
            .count_records(&empty_published.snapshot_id)
            .unwrap(),
        0
    );
    println!(
        "published_zero {} snapshot={} rows=0",
        empty.request().invocation_id,
        empty_published.snapshot_id
    );
}

fn reject_case(
    inputs: &FrozenInputs,
    root: &Path,
    pin: &AdapterRef,
    csv: &Path,
    profile: &str,
    needle: &str,
    setup: impl FnOnce(&InvocationWorkspace),
) {
    let w = inputs
        .prepare(root, profile, Utc::now() + Duration::seconds(30))
        .unwrap();
    setup(&w);
    let err = accept_invocation_commit(&w, &success(&w.request().invocation_id), pin).unwrap_err();
    rejected(err, needle);
    println!("{profile} {} rejected", w.request().invocation_id);
    restore(&w, csv);
}

fn restore(workspace: &InvocationWorkspace, csv: &Path) {
    #[cfg(windows)]
    fs::set_permissions(
        &workspace.request().input_path,
        csv.metadata().unwrap().permissions(),
    )
    .unwrap();
    #[cfg(not(windows))]
    let _ = (workspace, csv);
}

fn main() {
    if env::args().nth(1).as_deref() == Some("--driver") {
        return driver();
    }
    let root = env::temp_dir().join(format!("提交清单 {}", uuid::Uuid::new_v4()));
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
    fs::remove_dir_all(root).unwrap();
}
