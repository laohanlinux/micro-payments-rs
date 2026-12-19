use micro_payments_rs::{
    events::{Envelope, Event, transfer, wallet},
    money::Currency,
};
use serde_json::json;
use uuid::Uuid;

fn currency(code: &str) -> Currency {
    Currency::try_from(code).expect("a valid currency")
}

#[test]
fn event_envelope_uses_the_go_wire_fields_and_uuid_v7() {
    let aggregate_id = Uuid::new_v4();
    let event = Event::new(
        wallet::DEPOSIT_COMPLETED,
        aggregate_id,
        wallet::Deposit {
            transaction_id: Uuid::new_v4(),
            wallet: wallet::Wallet {
                id: Uuid::new_v4(),
                owner_id: Uuid::new_v4(),
                currency: currency("USD"),
            },
            amount: 1_500,
        },
    );

    assert_eq!(event.id.get_version_num(), 7);
    assert_eq!(event.event_type, "wallet.deposit.completed.v1");
    assert_eq!(event.aggregate_id, aggregate_id);

    let value = serde_json::to_value(&event).expect("serialize event");
    let object = value.as_object().expect("an event object");
    assert!(object.contains_key("id"));
    assert!(object.contains_key("type"));
    assert!(object.contains_key("aggregate_id"));
    assert!(object.contains_key("occurred_at"));
    assert!(object.contains_key("data"));
    assert!(!object.contains_key("event_type"));
    assert!(object["occurred_at"].is_string());
    assert_eq!(object["type"], "wallet.deposit.completed.v1");
}

#[test]
fn event_envelope_converts_between_typed_and_untyped_data() {
    let original = Event::new(
        transfer::COMPLETED,
        Uuid::new_v4(),
        transfer::Transfer {
            id: Uuid::new_v4(),
            user_id: Uuid::new_v4(),
            from_wallet_id: Uuid::new_v4(),
            to_wallet_id: Uuid::new_v4(),
            amount: 500,
            currency: currency("EUR"),
            state: "completed".to_owned(),
            failure_reason: String::new(),
        },
    );

    let envelope = original.clone().into_envelope().expect("typed to envelope");
    let json = serde_json::to_string(&envelope).expect("serialize envelope");
    let parsed: Envelope = serde_json::from_str(&json).expect("parse envelope");
    let decoded: Event<transfer::Transfer> = parsed.decode().expect("decode payload");
    assert_eq!(decoded, original);
}

#[test]
fn wallet_contract_matches_streams_subjects_and_conversion_payload() {
    assert_eq!(wallet::STREAM, "WALLET");
    assert_eq!(wallet::WALLET_CREATED, "wallet.wallet.created.v1");
    assert_eq!(wallet::DEPOSIT_COMPLETED, "wallet.deposit.completed.v1");
    assert_eq!(wallet::TRANSFER_COMPLETED, "wallet.transfer.completed.v1");
    assert_eq!(
        wallet::CONVERSION_COMPLETED,
        "wallet.conversion.completed.v1"
    );
    assert_eq!(
        wallet::subject(wallet::CONVERSION_COMPLETED),
        "wallet.events.conversion.completed.v1"
    );
    assert_eq!(wallet::subject("custom"), "wallet.events.custom");

    let conversion = wallet::Conversion {
        transaction_id: Uuid::new_v4(),
        quote_id: Uuid::new_v4(),
        from: wallet::Wallet {
            id: Uuid::new_v4(),
            owner_id: Uuid::new_v4(),
            currency: currency("USD"),
        },
        to: wallet::Wallet {
            id: Uuid::new_v4(),
            owner_id: Uuid::new_v4(),
            currency: currency("EUR"),
        },
        sold: 1_000,
        fee: 10,
        bought: 900,
        rate: micro_payments_rs::money::Rate::parse("0.9").unwrap(),
    };
    let value = serde_json::to_value(&conversion).expect("serialize conversion");
    assert_eq!(value["rate"], "0.9");
    assert_eq!(value["from"]["currency"], "USD");
    assert_eq!(value["to"]["currency"], "EUR");
    assert_eq!(value["sold"], 1_000);
}

#[test]
fn transfer_contract_omits_empty_failure_reason_and_roundtrips() {
    assert_eq!(transfer::STREAM, "TRANSFER");
    assert_eq!(transfer::COMPLETED, "transfer.completed.v1");
    assert_eq!(transfer::FAILED, "transfer.failed.v1");
    assert_eq!(transfer::REVIEW_REQUIRED, "transfer.review_required.v1");
    assert_eq!(
        transfer::subject(transfer::REVIEW_REQUIRED),
        "transfer.events.review_required.v1"
    );

    let mut event = transfer::Transfer {
        id: Uuid::new_v4(),
        user_id: Uuid::new_v4(),
        from_wallet_id: Uuid::new_v4(),
        to_wallet_id: Uuid::new_v4(),
        amount: 500,
        currency: currency("USD"),
        state: "completed".to_owned(),
        failure_reason: String::new(),
    };
    let value = serde_json::to_value(&event).unwrap();
    assert!(value.get("failure_reason").is_none());

    event.failure_reason = "insufficient_funds".to_owned();
    let value = serde_json::to_value(&event).unwrap();
    assert_eq!(value["failure_reason"], "insufficient_funds");
    let decoded: transfer::Transfer = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, event);

    let missing = json!({
        "id": Uuid::new_v4(),
        "user_id": Uuid::new_v4(),
        "from_wallet_id": Uuid::new_v4(),
        "to_wallet_id": Uuid::new_v4(),
        "amount": 1,
        "currency": "USD",
        "state": "completed"
    });
    let decoded: transfer::Transfer = serde_json::from_value(missing).unwrap();
    assert!(decoded.failure_reason.is_empty());
}
