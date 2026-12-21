//! Readiness checks for the admin service's upstream gRPC dependencies.

use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use payments_shared::{
    platform::{health::Check, rpc},
    proto::generated::{
        auth::v1 as auth_pb,
        services::{AuthServiceClient, TransferServiceClient},
        transfer::v1 as transfer_pb,
    },
};

fn call_context() -> rust_micro::Context {
    let mut ctx = rust_micro::Context::new(rust_micro::util::unique_id(""));
    ctx.set_deadline(Duration::from_secs(2));
    ctx
}

fn reachable(status: u16) -> bool {
    status == 401 || status == 403
}

pub fn auth_check(client: AuthServiceClient) -> Check {
    Arc::new(move || {
        let client = client.clone();
        let future: Pin<Box<dyn Future<Output = Result<(), String>> + Send>> =
            Box::pin(async move {
                match rpc::check(client.me(&call_context(), &auth_pb::MeRequest {}).await) {
                    Ok(_) => Ok(()),
                    Err(error) if reachable(error.status()) => Ok(()),
                    Err(error) => Err(error.to_string()),
                }
            });
        future
    })
}

pub fn transfer_check(client: TransferServiceClient) -> Check {
    Arc::new(move || {
        let client = client.clone();
        let future: Pin<Box<dyn Future<Output = Result<(), String>> + Send>> =
            Box::pin(async move {
                match rpc::check(
                    client
                        .get_transfer(
                            &call_context(),
                            &transfer_pb::GetTransferRequest {
                                transfer_id: String::new(),
                            },
                        )
                        .await,
                ) {
                    Ok(_) => Ok(()),
                    Err(error) if reachable(error.status()) => Ok(()),
                    Err(error) => Err(error.to_string()),
                }
            });
        future
    })
}
