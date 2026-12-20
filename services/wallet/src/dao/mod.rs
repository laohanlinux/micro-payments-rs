//! Data access for the wallet service's PostgreSQL tables.

pub mod account;
pub mod fx;
pub mod hold;
pub mod ledger;
pub mod outbox;

pub use account::{
    Account, AccountBalance, AccountKind, CreateAccountParams, GetSystemAccountParams,
    GetWalletByCurrencyParams, create_account, get_account, get_account_balance,
    get_system_account, get_wallet_by_currency, list_accounts_by_owner, lock_account,
};
pub use fx::{
    ConversionRow, CreateQuoteParams, FxQuote, LockQuoteParams, LockQuoteRow, UseQuoteParams,
    create_quote, list_conversions, lock_quote, use_quote,
};
pub use hold::{
    CreateHoldParams, Hold, HoldStatus, SettleHoldParams, create_hold, get_hold, lock_hold,
    settle_hold,
};
pub use ledger::{
    BalanceBeforeParams, CreateEntryParams, Entry, EntryDirection, ListEntriesByAccountParams,
    StatementPageParams, StatementPageRow, Transaction, TrialBalanceRow, balance_before,
    create_entry, create_transaction, list_entries_by_account, statement_page, trial_balance,
};
pub use outbox::{InsertOutboxEventParams, insert_outbox_event};
