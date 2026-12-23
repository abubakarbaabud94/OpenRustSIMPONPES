// `sqlx::migrate!` embeds the files at compile time, so rebuild when they change.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
