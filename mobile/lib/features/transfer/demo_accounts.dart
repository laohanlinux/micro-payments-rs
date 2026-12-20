/// A recipient wallet shown on the transfer page for quick selection.
class TransferAccount {
  const TransferAccount({
    required this.name,
    required this.email,
    required this.currency,
    required this.walletId,
  });

  final String name;
  final String email;
  final String currency;
  final String walletId;
}

/// Demo recipients for the local stack.
///
/// Wallet IDs are generated when the demo users and wallets are created; update
/// this list when pointing the app at a different environment.
const List<TransferAccount> demoTransferAccounts = [
  TransferAccount(
    name: 'Bob',
    email: 'bob@example.com',
    currency: 'USD',
    walletId: '95ec3d2e-400d-425b-8bc5-385545f9567b',
  ),
  TransferAccount(
    name: 'Bob',
    email: 'bob@example.com',
    currency: 'EUR',
    walletId: '69e73a5c-fac4-49f6-8a92-b26a558ed9f0',
  ),
  TransferAccount(
    name: 'Carol',
    email: 'carol@example.com',
    currency: 'USD',
    walletId: '8a63e23f-97c1-400f-93d7-8e2fecbfecae',
  ),
  TransferAccount(
    name: 'Carol',
    email: 'carol@example.com',
    currency: 'EUR',
    walletId: 'f35c459c-d3b4-49f2-ac4c-b7fd68c5d4dd',
  ),
];
