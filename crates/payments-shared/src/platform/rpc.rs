//! Typed RPC errors carried in proto responses.
//!
//! Expected 4xx errors travel in `common.v1.Result`; internal, transport, and
//! 5xx errors stay in the rust-micro error envelope.

use std::collections::BTreeMap;

use crate::{
    platform::errors::{AppError, status_for_code},
    proto::generated::{
        auth::v1 as auth, common::v1, transfer::v1 as transfer, wallet::v1 as wallet,
        webhook::v1 as webhook,
    },
};

pub type RpcResult = v1::Result;

/// Every RPC response that can carry an expected error.
pub trait HasResult {
    fn rpc_result(&self) -> Option<&RpcResult>;
    fn set_rpc_result(&mut self, result: RpcResult);
}

macro_rules! impl_has_result {
    ($($response:path),+ $(,)?) => {
        $(
            impl HasResult for $response {
                fn rpc_result(&self) -> Option<&RpcResult> {
                    self.result.as_ref()
                }

                fn set_rpc_result(&mut self, result: RpcResult) {
                    self.result = Some(result);
                }
            }
        )+
    };
}

impl_has_result!(
    auth::RegisterResponse,
    auth::LoginResponse,
    auth::RefreshResponse,
    auth::LogoutResponse,
    auth::MeResponse,
    auth::GetUserResponse,
    auth::ListUsersResponse,
    auth::SetUserRolesResponse,
    auth::ListAuditLogResponse,
    wallet::CreateWalletResponse,
    wallet::GetWalletResponse,
    wallet::GetBalanceResponse,
    wallet::DepositResponse,
    wallet::TransferResponse,
    wallet::ListEntriesResponse,
    wallet::GetStatementResponse,
    wallet::QuoteResponse,
    wallet::ConvertResponse,
    wallet::ListConversionsResponse,
    wallet::HoldResponse,
    wallet::CaptureResponse,
    wallet::ReleaseResponse,
    wallet::DescribeWalletResponse,
    transfer::CreateTransferResponse,
    transfer::GetTransferResponse,
    transfer::ApproveTransferResponse,
    transfer::RejectTransferResponse,
    transfer::ListReviewTransfersResponse,
    transfer::ListTransfersResponse,
    transfer::GetReviewTransferDetailResponse,
    transfer::ListAuditLogResponse,
    webhook::CreateEndpointResponse,
    webhook::ListEndpointsResponse,
    webhook::DeleteEndpointResponse,
    webhook::ListDeliveriesResponse,
    webhook::ReplayDeliveryResponse,
);

/// Converts a handler result into the RPC response or rust-micro error.
pub fn finish<T>(result: Result<T, AppError>, service: &str) -> rust_micro::Result<T>
where
    T: HasResult + Default,
{
    match result {
        Ok(response) => Ok(response),
        Err(error) if error.status() < 500 => {
            let mut response = T::default();
            response.set_rpc_result(error.to_rpc_result());
            Ok(response)
        }
        Err(error) => Err(error.to_micro_error(service)),
    }
}

/// Decodes a client response, turning both wire envelopes into `AppError`.
pub fn check<T: HasResult>(response: rust_micro::Result<T>) -> Result<T, AppError> {
    let response = response.map_err(AppError::from_micro_error)?;
    if let Some(result) = response.rpc_result() {
        return Err(AppError::from_rpc_result(result));
    }
    Ok(response)
}

impl AppError {
    pub fn to_rpc_result(&self) -> RpcResult {
        RpcResult {
            err_code: self.code().to_owned(),
            message: self.client_message().to_owned(),
            fields: self
                .fields()
                .map(|fields| {
                    fields
                        .iter()
                        .map(|(field, message)| (field.clone(), message.clone()))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    pub fn from_rpc_result(result: &RpcResult) -> Self {
        let Some(status) = status_for_code(&result.err_code) else {
            return Self::internal(std::io::Error::other(format!(
                "unknown RPC result code: {}",
                result.err_code
            )));
        };
        if status >= 500 {
            return Self::internal(std::io::Error::other(format!(
                "unexpected RPC result code: {}",
                result.err_code
            )));
        }
        let fields: BTreeMap<String, String> = result
            .fields
            .iter()
            .map(|(field, message)| (field.clone(), message.clone()))
            .collect();
        if result.err_code == "invalid_input" && !fields.is_empty() {
            return Self::validation_with_message(fields, result.message.clone());
        }
        Self::request(result.err_code.clone(), result.message.clone())
    }
}
