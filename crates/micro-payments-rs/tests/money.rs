use micro_payments_rs::money::{
    Currency, Direction, FxError, LedgerError, Money, MoneyError, NewTransaction, Posting,
    Provider as _, Rate, Rounding, Static, convert, cost, dev_rates, fee, format as format_money,
};

fn currency(code: &str) -> Currency {
    Currency::try_from(code).expect("a valid currency")
}

fn money(amount: i64, code: &str) -> Money {
    Money::new(amount, currency(code))
}

fn rate(value: &str) -> Rate {
    Rate::parse(value).expect("a valid rate")
}

#[test]
fn currency_validates_shape_and_exposes_minor_units() {
    assert_eq!(currency("USD").as_str(), "USD");
    assert_eq!(currency("EUR").minor_exponent(), Some(2));
    assert_eq!(currency("GBP").minor_exponent(), Some(2));
    assert_eq!(currency("USD").minor_exponent(), Some(2));
    assert_eq!(currency("JPY").minor_exponent(), Some(0));
    assert_eq!(currency("KWD").minor_exponent(), Some(3));
    assert_eq!(currency("CAD").minor_exponent(), None);

    for invalid in ["", "usd", "US", "USDD", "U$D", "ÜSD"] {
        assert!(Currency::try_from(invalid).is_err(), "accepted {invalid:?}");
    }

    assert_eq!(serde_json::to_string(&currency("USD")).unwrap(), "\"USD\"");
    assert_eq!(
        serde_json::from_str::<Currency>("\"EUR\"").unwrap(),
        currency("EUR")
    );
    assert!(serde_json::from_str::<Currency>("\"eur\"").is_err());
}

#[test]
fn rate_parsing_is_exact_and_rejects_non_decimal_forms() {
    for value in ["0.9215", "151.37", "0.0066063", "1", "0.0000000001"] {
        let parsed = rate(value);
        assert_eq!(parsed.to_string(), value);
    }
    assert_eq!(rate("0.9215").scaled(), 9_215_000_000);
    assert_eq!(rate("01.50").to_string(), "1.5");
    assert_eq!(rate("1.").to_string(), "1");

    for invalid in [
        "",
        "0",
        "-1",
        "+1",
        "1e3",
        ".5",
        "1.2.3",
        "0.00000000001",
        "0.0000000000",
        "NaN",
        "1.a",
    ] {
        assert!(Rate::parse(invalid).is_err(), "accepted {invalid:?}");
    }
    assert!(Rate::try_from(0).is_err());
    assert!(Rate::try_from(-1).is_err());
    assert_eq!(Rate::try_from(9_215_000_000).unwrap().to_string(), "0.9215");
    assert_eq!(i64::from(rate("0.9215")), 9_215_000_000);

    assert_eq!(
        serde_json::to_string(&rate("0.9215")).unwrap(),
        "\"0.9215\""
    );
    assert_eq!(
        serde_json::from_str::<Rate>("\"0.9215\"").unwrap(),
        rate("0.9215")
    );
    assert!(serde_json::from_str::<Rate>("0.9215").is_err());
}

#[test]
fn money_checks_currency_overflow_and_wire_shape() {
    let usd = money(100, "USD");
    assert_eq!(
        usd.checked_add(money(25, "USD")).unwrap(),
        money(125, "USD")
    );
    assert_eq!(usd.checked_sub(money(25, "USD")).unwrap(), money(75, "USD"));
    assert_eq!(
        usd.checked_add(money(1, "EUR")),
        Err(MoneyError::CurrencyMismatch {
            left: currency("USD"),
            right: currency("EUR"),
        })
    );
    assert_eq!(
        money(i64::MAX, "USD").checked_add(money(1, "USD")),
        Err(MoneyError::Overflow)
    );
    assert_eq!(
        money(i64::MIN, "USD").checked_sub(money(1, "USD")),
        Err(MoneyError::Overflow)
    );

    assert_eq!(
        serde_json::to_string(&money(1_500, "USD")).unwrap(),
        r#"{"amount":1500,"currency":"USD"}"#
    );
    assert_eq!(
        serde_json::from_str::<Money>(r#"{"amount":1500,"currency":"USD"}"#).unwrap(),
        money(1_500, "USD")
    );
}

#[test]
fn conversions_match_go_rounding_vectors() {
    let cases = [
        (10_000, "USD", "EUR", "0.9215", Rounding::Down, 9_215),
        (1_000, "USD", "EUR", "0.9215", Rounding::Down, 921),
        (1_000, "USD", "EUR", "0.9215", Rounding::Up, 922),
        (1_000, "USD", "JPY", "151.37", Rounding::Down, 1_513),
        (1_000, "JPY", "USD", "0.0066063", Rounding::Down, 660),
        (1, "JPY", "USD", "0.0066063", Rounding::Down, 0),
        (10_000, "USD", "KWD", "0.3071", Rounding::Down, 30_710),
        (
            100_000_000,
            "USD",
            "JPY",
            "151.37",
            Rounding::Down,
            151_370_000,
        ),
    ];

    for (amount, from, to, exchange, rounding, expected) in cases {
        let converted =
            convert(money(amount, from), currency(to), rate(exchange), rounding).expect("convert");
        assert_eq!(converted, money(expected, to));
    }
}

#[test]
fn cost_rounds_up_to_the_cheapest_amount_that_covers_the_target() {
    let usd_to_eur = rate("0.9215");
    let usd_cost = cost(money(5_000, "EUR"), currency("USD"), usd_to_eur).expect("cost");
    assert_eq!(usd_cost, money(5_426, "USD"));
    assert_eq!(
        convert(usd_cost, currency("EUR"), usd_to_eur, Rounding::Down).unwrap(),
        money(5_000, "EUR")
    );
    let short = convert(
        money(usd_cost.minor() - 1, "USD"),
        currency("EUR"),
        usd_to_eur,
        Rounding::Down,
    )
    .unwrap();
    assert!(short.minor() < 5_000);

    assert_eq!(
        cost(money(1_000, "JPY"), currency("USD"), rate("151.37")).unwrap(),
        money(661, "USD")
    );
    assert_eq!(
        cost(money(9_215, "EUR"), currency("USD"), usd_to_eur).unwrap(),
        money(10_000, "USD")
    );
}

#[test]
fn fees_round_up_and_reject_invalid_input() {
    assert_eq!(fee(money(10_000, "USD"), 50).unwrap(), money(50, "USD"));
    assert_eq!(fee(money(5_426, "USD"), 50).unwrap(), money(28, "USD"));
    assert_eq!(fee(money(1, "USD"), 50).unwrap(), money(1, "USD"));
    assert_eq!(fee(money(10_000, "USD"), 0).unwrap(), money(0, "USD"));
    assert_eq!(
        fee(money(100, "USD"), -1),
        Err(FxError::InvalidBasisPoints(-1))
    );
    assert_eq!(
        fee(money(i64::MAX, "USD"), i64::MAX),
        Err(FxError::AmountTooLarge)
    );
}

#[test]
fn formatting_uses_each_currencys_minor_units() {
    assert_eq!(format_money(money(1_500, "USD")).unwrap(), "15.00");
    assert_eq!(format_money(money(-5, "USD")).unwrap(), "-0.05");
    assert_eq!(format_money(money(0, "USD")).unwrap(), "0.00");
    assert_eq!(format_money(money(1_500, "JPY")).unwrap(), "1500");
    assert_eq!(format_money(money(1_500, "KWD")).unwrap(), "1.500");
    assert_eq!(
        format_money(money(i64::MIN, "USD")).unwrap(),
        "-92233720368547758.08"
    );
    assert_eq!(
        format_money(money(100, "CAD")),
        Err(FxError::UnsupportedCurrency(currency("CAD")))
    );
}

#[test]
fn conversion_rejects_unsupported_currency_and_overflow() {
    let unsupported = convert(
        money(100, "CAD"),
        currency("USD"),
        rate("0.9215"),
        Rounding::Down,
    );
    assert_eq!(
        unsupported,
        Err(FxError::UnsupportedCurrency(currency("CAD")))
    );
    assert_eq!(
        convert(
            money(i64::MAX, "USD"),
            currency("JPY"),
            rate("151.37"),
            Rounding::Down
        ),
        Err(FxError::AmountTooLarge)
    );
}

#[test]
fn ledger_balances_each_currency_independently() {
    let transaction = NewTransaction::new(vec![
        Posting::new("usd-settlement", Direction::Debit, money(100, "USD")),
        Posting::new("usd-wallet", Direction::Credit, money(100, "USD")),
        Posting::new("eur-fx", Direction::Credit, money(50, "EUR")),
        Posting::new("eur-customer", Direction::Debit, money(50, "EUR")),
    ]);
    assert_eq!(transaction.validate(), Ok(()));
    assert_eq!(transaction.postings().len(), 4);

    assert_eq!(
        NewTransaction::<&str>::new(Vec::new()).validate(),
        Err(LedgerError::Empty)
    );
    assert_eq!(
        NewTransaction::new(vec![Posting::new("a", Direction::Debit, money(0, "USD"))]).validate(),
        Err(LedgerError::NonPositiveAmount)
    );
    assert_eq!(
        NewTransaction::new(vec![Posting::new("a", Direction::Credit, money(-1, "USD"))])
            .validate(),
        Err(LedgerError::NonPositiveAmount)
    );
    assert_eq!(
        NewTransaction::new(vec![
            Posting::new("a", Direction::Debit, money(100, "USD")),
            Posting::new("b", Direction::Credit, money(99, "USD")),
        ])
        .validate(),
        Err(LedgerError::Unbalanced(currency("USD")))
    );
}

#[tokio::test]
async fn static_provider_and_dev_rates_resolve_pairs() {
    let static_rates =
        Static::from_json(r#"{"USD/EUR":"0.9215","EUR/USD":"1.0852"}"#).expect("static rates");
    assert_eq!(
        static_rates
            .rate(currency("USD"), currency("EUR"))
            .await
            .unwrap(),
        rate("0.9215")
    );
    assert!(matches!(
        static_rates.rate(currency("GBP"), currency("USD")).await,
        Err(micro_payments_rs::money::ProviderError::NoRate { .. })
    ));

    let development = dev_rates("development").expect("development rates");
    assert_eq!(
        development
            .rate(currency("USD"), currency("JPY"))
            .await
            .unwrap(),
        rate("151.37")
    );
    assert!(matches!(
        dev_rates("production"),
        Err(micro_payments_rs::money::ProviderError::DevRatesInProduction)
    ));
    assert!(Static::from_json("not json").is_err());
    assert!(Static::from_json(r#"{"USD":"0.9215"}"#).is_err());
    assert!(Static::from_json(r#"{"USD/EUR":"not-a-rate"}"#).is_err());
}
