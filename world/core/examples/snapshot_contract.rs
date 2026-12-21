fn main() -> std::io::Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    zeroshot_world_core::world::schema::generate::write(&root)
}
