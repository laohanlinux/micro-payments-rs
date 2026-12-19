fn main() -> Result<(), Box<dyn std::error::Error>> {
    micro_build::Builder::new()
        .include("proto")
        .compile_proto("proto/wallet/v1/wallet.proto")
        .compile_proto("proto/auth/v1/auth.proto")
        .compile_proto("proto/transfer/v1/transfer.proto")
        .compile_proto("proto/webhook/v1/webhook.proto")
        .compile_proto("proto/events/v1/events.proto")
        .emit_json(true)
        .compile()?;
    println!("cargo:rerun-if-changed=proto/wallet/v1/wallet.proto");
    println!("cargo:rerun-if-changed=proto/auth/v1/auth.proto");
    println!("cargo:rerun-if-changed=proto/transfer/v1/transfer.proto");
    println!("cargo:rerun-if-changed=proto/webhook/v1/webhook.proto");
    println!("cargo:rerun-if-changed=proto/events/v1/events.proto");
    Ok(())
}
