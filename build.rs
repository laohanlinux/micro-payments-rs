fn main() -> Result<(), Box<dyn std::error::Error>> {
    micro_build::Builder::new()
        .include("proto")
        .compile_proto("proto/wallet/v1/wallet.proto")
        .emit_json(true)
        .compile()?;
    println!("cargo:rerun-if-changed=proto/wallet/v1/wallet.proto");
    Ok(())
}
