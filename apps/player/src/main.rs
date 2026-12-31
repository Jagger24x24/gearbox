#[cfg(not(target_arch = "wasm32"))]
fn main() -> anyhow::Result<()> {
    gearbox_player::main()
}

#[cfg(target_arch = "wasm32")]
fn main() {
    gearbox_player::main();
}
