fn main() -> Result<(), Box<dyn std::error::Error>> {
    micro_build::Builder::new()
        .include("proto")
        .compile_proto("proto/wallet/v1/wallet.proto")
        .compile_proto("proto/auth/v1/auth.proto")
        .emit_json(true)
        .compile()?;
    println!("cargo:rerun-if-changed=proto/wallet/v1/wallet.proto");
    println!("cargo:rerun-if-changed=proto/auth/v1/auth.proto");
    Ok(())
}
