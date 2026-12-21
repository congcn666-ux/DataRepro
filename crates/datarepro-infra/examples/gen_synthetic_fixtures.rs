use std::path::PathBuf;

use datarepro_infra::synthetic::write_synthetic_csv_fixtures;

fn main() {
    let target_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("synthetic");

    if let Err(err) = write_synthetic_csv_fixtures(&target_dir) {
        eprintln!("生成合成样本失败: {err}");
        std::process::exit(1);
    }
    println!("已生成 S0/S1 合成样本到: {}", target_dir.display());
}
