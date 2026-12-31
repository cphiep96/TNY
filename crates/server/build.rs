fn main() {
    // rust-embed cần thư mục này tồn tại, kể cả khi chưa build giao diện.
    let dist = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist");
    let _ = std::fs::create_dir_all(&dist);
    println!("cargo:rerun-if-changed=../../dist");
}
